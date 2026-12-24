//! A deliberately small LEF reader for a combined technology + cell library.
use crate::{db::*, lexer::Tokens, Result};
use std::collections::BTreeMap;

// Keep decimal conversion exact. Never round a master width onto the site grid.
fn distance(t: &mut Tokens<'_>, dbu: Coord) -> Result<Coord> {
    let s = t.next()?;
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let bad = || format!("invalid or off-grid distance '{s}' at {dbu} DBU/um");
    if whole.is_empty()
        || frac.len() > 9
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    let scale = 10_i64.pow(frac.len() as u32);
    let value = whole.parse::<Coord>().map_err(|_| bad())?;
    let sub = frac.parse::<Coord>().unwrap_or(0) * dbu;
    if sub % scale != 0 || value > i32::MAX as Coord {
        return Err(bad());
    }
    let n = value * dbu + sub / scale;
    if n > i32::MAX as Coord {
        return Err(bad());
    }
    Ok(n)
}

fn size(t: &mut Tokens<'_>, dbu: Coord) -> Result<Point> {
    let w = distance(t, dbu)?;
    t.expect("BY")?;
    let h = distance(t, dbu)?;
    t.expect(";")?;
    if w == 0 || h == 0 {
        return Err("SIZE must be positive".into());
    }
    Ok((w, h))
}

fn symmetry(t: &mut Tokens<'_>) -> Result<()> {
    let mut flip = false;
    while !t.eat(";") {
        match t.next()? {
            "X" => flip = true,
            "Y" => (),
            other => return Err(format!("unsupported symmetry {other}")),
        }
    }
    if !flip {
        return Err("SYMMETRY X required for alternating N/FS rows".into());
    }
    Ok(())
}

fn layer(t: &mut Tokens<'_>, dbu: Coord) -> Result<(String, Coord, Coord)> {
    let name = t.name()?;
    t.expect("TYPE")?;
    t.expect("ROUTING")?;
    t.expect(";")?;
    let mut width = None;
    let mut spacing = 0;
    while !t.eat("END") {
        match t.next()? {
            "DIRECTION" => {
                if !t.eat("HORIZONTAL") {
                    t.expect("VERTICAL")?;
                }
            }
            "SPACING" => spacing = spacing.max(distance(t, dbu)?),
            "PITCH" | "OFFSET" => {
                distance(t, dbu)?;
            }
            "WIDTH" if width.is_none() => width = Some(distance(t, dbu)?),
            s => return Err(format!("unsupported layer property {s}")),
        }
        t.expect(";")?;
    }
    t.expect(&name)?;
    let w = width
        .filter(|w| *w > 0)
        .ok_or("expected a positive routing WIDTH")?;
    Ok((name, w, spacing))
}

fn pin(
    t: &mut Tokens<'_>,
    lib: &Library,
    extent: Point,
) -> Result<(String, Direction, Vec<[Coord; 4]>)> {
    let name = t.name()?;
    t.expect("DIRECTION")?;
    let dir = match t.next()? {
        "INPUT" => Direction::Input,
        "OUTPUT" => Direction::Output,
        s => return Err(format!("unsupported pin direction {s}")),
    };
    t.expect(";")?;
    if t.eat("USE") {
        t.expect("SIGNAL")?;
        t.expect(";")?;
    }
    t.expect("PORT")?;
    t.expect("LAYER")?;
    t.expect(&lib.layer)?;
    t.expect(";")?;
    let mut ports = Vec::new();
    loop {
        t.expect("RECT")?;
        let x1 = distance(t, lib.dbu)?;
        let y1 = distance(t, lib.dbu)?;
        let x2 = distance(t, lib.dbu)?;
        let y2 = distance(t, lib.dbu)?;
        if x1 >= x2 || y1 >= y2 || x2 > extent.0 || y2 > extent.1 {
            return Err(format!("invalid RECT for pin {name}"));
        }
        ports.push([x1, y1, x2, y2]);
        t.expect(";")?;
        if t.eat("END") {
            break;
        }
    }
    t.expect("END")?;
    t.expect(&name)?;
    Ok((name, dir, ports))
}

fn master(t: &mut Tokens<'_>, lib: &Library) -> Result<(String, Master)> {
    let name = t.name()?;
    t.expect("CLASS")?;
    t.expect("CORE")?;
    t.expect(";")?;
    if t.eat("ORIGIN") {
        if distance(t, lib.dbu)? != 0 || distance(t, lib.dbu)? != 0 {
            return Err(format!("{name} needs ORIGIN 0 0"));
        }
        t.expect(";")?;
    }
    t.expect("SIZE")?;
    let (w, h) = size(t, lib.dbu)?;
    if w % lib.pitch != 0 || h != lib.height {
        return Err(format!(
            "{name} must be one row high and an integer number of sites wide"
        ));
    }
    t.expect("SYMMETRY")?;
    symmetry(t)?;
    t.expect("SITE")?;
    t.expect(&lib.site)?;
    t.expect(";")?;
    let mut pins = BTreeMap::new();
    let mut ports = BTreeMap::new();
    while t.eat("PIN") {
        let (key, dir, rects) = pin(t, lib, (w, h))?;
        ports.insert(key.clone(), rects);
        if pins.insert(key.clone(), dir).is_some() {
            return Err(format!("duplicate pin {name}.{key}"));
        }
    }
    if pins.is_empty() {
        return Err(format!("missing pins on {name}"));
    }
    t.expect("END")?;
    t.expect(&name)?;
    Ok((
        name,
        Master {
            width_sites: w / lib.pitch,
            pins,
            ports,
        },
    ))
}

pub fn read(input: &str) -> Result<Library> {
    let mut t = Tokens::new(input, true)?;
    if t.eat("VERSION") {
        t.expect("5.8")?;
        t.expect(";")?;
    }
    if t.eat("BUSBITCHARS") {
        t.expect("\"[]\"")?;
        t.expect(";")?;
    }
    if t.eat("DIVIDERCHAR") {
        t.expect("\"/\"")?;
        t.expect(";")?;
    }
    t.expect("UNITS")?;
    t.expect("DATABASE")?;
    t.expect("MICRONS")?;
    let dbu = t.next()?.parse::<Coord>().map_err(|_| "invalid DBU")?;
    if !matches!(
        dbu,
        100 | 200 | 400 | 800 | 1000 | 2000 | 4000 | 8000 | 10000 | 20000
    ) {
        return Err(format!("unsupported DBU {dbu}"));
    }
    t.expect(";")?;
    t.expect("END")?;
    t.expect("UNITS")?;
    t.expect("LAYER")?;
    let (layer, pin_width, pin_spacing) = layer(&mut t, dbu)?;
    t.expect("SITE")?;
    let site = t.name()?;
    t.expect("CLASS")?;
    t.expect("CORE")?;
    t.expect(";")?;
    t.expect("SYMMETRY")?;
    symmetry(&mut t)?;
    t.expect("SIZE")?;
    let (pitch, height) = size(&mut t, dbu)?;
    t.expect("END")?;
    t.expect(&site)?;
    let mut lib = Library {
        dbu,
        site,
        pitch,
        height,
        layer,
        pin_width,
        pin_spacing,
        masters: BTreeMap::new(),
    };
    while t.eat("MACRO") {
        let (name, m) = master(&mut t, &lib)?;
        if lib.masters.insert(name.clone(), m).is_some() {
            return Err(format!("duplicate MACRO {name}"));
        }
    }
    if lib.masters.is_empty() {
        return Err(t.err("expected MACRO"));
    }
    t.expect("END")?;
    t.expect("LIBRARY")?;
    if t.peek().is_some() {
        return Err(t.err("trailing LEF data"));
    }
    Ok(lib)
}
