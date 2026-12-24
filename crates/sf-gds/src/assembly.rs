//! Assemble a new stream top from existing physical masters, never LEF placeholders.
use super::{Document, Element, Properties, decode};
use sf_core::{Cell, CellId, Instance, Point, Rect, Shape, Text, Transform};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// All coordinates are signed integer DBU in the source GDS grid. The die is
/// a validation boundary. No process-specific layer is inferred from it.
#[derive(Debug)]
pub struct Assembly {
    pub top: String,
    pub dbu_per_micron: i64,
    pub die: [i64; 4],
    pub instances: Vec<Placed>,
    pub boxes: Vec<StreamBox>,
    pub labels: Vec<StreamLabel>,
}

/// Lower-left placement of a zero-origin physical macro. The dimensions refer
/// to the placement site, which can differ from the extent of drawn geometry.
#[derive(Debug)]
pub struct Placed {
    pub name: String,
    pub master: String,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    /// DEF orientations N and FS.
    pub orient: String,
}

#[derive(Debug)]
pub struct StreamBox {
    pub layer: u16,
    pub datatype: u16,
    /// [xmin, ymin, xmax, ymax] in the top cell.
    pub rect: [i64; 4],
}

#[derive(Debug)]
pub struct StreamLabel {
    pub layer: u16,
    pub texttype: u16,
    pub x: i64,
    pub y: i64,
    pub text: String,
}

// The u16 record length includes a four-byte header and even-byte padding.
const MAX_PAYLOAD: usize = 65530;

fn printable(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= MAX_PAYLOAD && !s.chars().any(char::is_control)
}

fn check_grid(library: &Document, dbu: i64) -> Result<(), String> {
    // Only compare physical units. The user-unit scale (the first REAL8)
    // can legitimately differ. Allow REAL8 / binary64 unit conversion
    // roundoff only if the nearest integer DBU is unambiguous.
    let per_micron = 1e-6 / library.dbu_m();
    let tolerance = 8.0 * f64::EPSILON * per_micron;
    if dbu <= 0 || tolerance >= 0.5 || (per_micron - dbu as f64).abs() > tolerance {
        return Err(format!(
            "DBU mismatch: expected {dbu} DBU/µm, master library has {per_micron}"
        ));
    }
    Ok(())
}

fn rectangle([x, y, right, top]: [i64; 4]) -> Result<Rect, String> {
    if x >= right || y >= top {
        return Err("Non-positive rectangle extent".into());
    }
    if [x, y, right, top]
        .iter()
        .any(|v| i32::try_from(*v).is_err())
    {
        return Err("Rectangle outside signed 32-bit GDS coordinates".into());
    }
    Ok(Rect {
        min: Point { x, y },
        max: Point { x: right, y: top },
    })
}

fn contains(die: Rect, p: Point) -> bool {
    (die.min.x..=die.max.x).contains(&p.x) && (die.min.y..=die.max.y).contains(&p.y)
}

fn check_bounds(die: Rect, r: Rect, object: impl fmt::Display) -> Result<(), String> {
    if contains(die, r.min) && contains(die, r.max) {
        return Ok(());
    }
    let xy = |b: Rect| [b.min.x, b.min.y, b.max.x, b.max.y];
    Err(format!(
        "{object} outside die {:?}, got {:?} DBU",
        xy(die),
        xy(r)
    ))
}

impl Placed {
    fn footprint(&self) -> Result<Rect, String> {
        let right = self
            .x
            .checked_add(self.width)
            .ok_or("Placement X overflow")?;
        let top = self
            .y
            .checked_add(self.height)
            .ok_or("Placement Y overflow")?;
        rectangle([self.x, self.y, right, top])
    }
}

/// Sweep half-open placement boxes. Ends precede starts at the same X so
/// abutting sites are legal. Active Y intervals never overlap, so one ordered
/// lookup suffices even with cells of different heights.
fn check_sites(library: &Document, cells: &[Placed], die: Rect) -> Result<(), String> {
    if cells.is_empty() {
        return Err("Missing physical instances".into());
    }
    let mut names = BTreeSet::new();
    let mut dimensions = BTreeMap::new();
    let mut events = Vec::new();
    for (i, p) in cells.iter().enumerate() {
        if !printable(&p.name) || !names.insert(&p.name) {
            return Err(format!("Invalid or duplicate instance name at index {i}"));
        }
        if !printable(&p.master) || !p.master.is_ascii() {
            return Err(format!("Invalid GDS master name for {}", p.name));
        }
        let size = (p.width, p.height);
        if let Some(previous) = dimensions.insert(&p.master, size) {
            if previous != size {
                return Err(format!("Inconsistent site sizes for {}", p.master));
            }
        } else {
            let key = CellId(p.master.clone());
            let s = library
                .summaries()
                .get(&key)
                .ok_or_else(|| format!("Missing GDS master {}", p.master))?;
            if s.occurrences == 0 && s.polygon_occurrences == 0 && s.path_occurrences == 0 {
                return Err(format!("GDS master {} has no physical geometry", p.master));
            }
            if s.bbox_estimated {
                return Err(format!("Cannot check estimated bounds of {}", p.master));
            }
        }
        let site = p.footprint()?;
        check_bounds(die, site, format_args!("Placement {}", p.name))?;
        events.push((site.min.x, true, i));
        events.push((site.max.x, false, i));
    }
    events.sort_unstable();
    let mut active = BTreeMap::<i64, (i64, &str)>::new();
    for (_, enter, i) in events {
        let p = &cells[i];
        if !enter {
            active.remove(&p.y);
            continue;
        }
        let top = p.y.checked_add(p.height).ok_or("Placement Y overflow")?;
        if let Some((_, &(end, other))) = active.range(..top).next_back()
            && end > p.y
        {
            return Err(format!("Overlapping placements: {} and {other}", p.name));
        }
        active.insert(p.y, (top, &p.name));
    }
    Ok(())
}

fn place(cells: Vec<Placed>) -> Result<(Cell, Properties), String> {
    let mut top = Cell::default();
    let mut props = Properties::new();
    for (i, p) in cells.into_iter().enumerate() {
        let site = p.footprint()?;
        let mut inst = Instance::new(CellId(p.master), site.min);
        match p.orient.as_str() {
            "N" => {}
            "FS" => {
                // GDS STRANS reflects about local Y=0. Anchor the reflected
                // cell at the top of the site to keep its lower left fixed.
                inst.origin.y = site.max.y;
                inst.transform = Some(Transform {
                    reflected: true,
                    ..Default::default()
                });
            }
            _ => {
                return Err(format!(
                    "Unsupported orientation for {}: expected N or FS",
                    p.name
                ));
            }
        }
        top.instances.push(inst);
        props.insert(Element::Instance(i), vec![(61, p.name)]);
    }
    Ok((top, props))
}

fn keep_reachable(doc: &mut Document, top: &CellId) {
    let mut needed = BTreeSet::from([top.clone()]);
    let mut pending = vec![top.clone()];
    while let Some(id) = pending.pop() {
        for inst in &doc.layout.cells[&id].instances {
            if needed.insert(inst.target.clone()) {
                pending.push(inst.target.clone());
            }
        }
    }
    doc.layout.cells.retain(|id, _| needed.contains(id));
    doc.cell_dates.retain(|id, _| needed.contains(id));
    doc.properties.retain(|id, _| needed.contains(id));
}

/// Keep the complete referenced library subtrees and their original metadata.
/// New SREFs use property 61 to retain instance names. Successful serialization
/// verifies the stream structure, not connectivity, DRC, LVS or process options.
pub fn assemble(mut library: Document, spec: Assembly) -> Result<Document, String> {
    check_grid(&library, spec.dbu_per_micron)?;
    if !printable(&spec.top) || !spec.top.is_ascii() {
        return Err("Invalid top cell name".into());
    }
    let id = CellId(spec.top);
    if library.layout.cells.contains_key(&id) {
        return Err("Top cell already exists in GDS library".into());
    }
    let die = rectangle(spec.die).map_err(|err| format!("Die: {err}"))?;
    check_sites(&library, &spec.instances, die)?;
    let (mut cell, props) = place(spec.instances)?;
    for (i, b) in spec.boxes.into_iter().enumerate() {
        let rect = rectangle(b.rect).map_err(|err| format!("Top rectangle {i}: {err}"))?;
        check_bounds(
            die,
            rect,
            format_args!("Top rectangle {i} on {}/{}", b.layer, b.datatype),
        )?;
        cell.shapes.push(Shape {
            layer: b.layer,
            datatype: b.datatype,
            rect,
        });
    }
    for (i, l) in spec.labels.into_iter().enumerate() {
        if !printable(&l.text) {
            return Err(format!("Invalid text label {i}"));
        }
        let origin = Point { x: l.x, y: l.y };
        check_bounds(
            die,
            Rect {
                min: origin,
                max: origin,
            },
            format_args!("Top label {i} on {}/{}", l.layer, l.texttype),
        )?;
        cell.texts.push(Text {
            layer: l.layer,
            text_type: l.texttype,
            origin,
            string: l.text,
            presentation: None,
            path_type: None,
            width: None,
            transform: None,
        });
    }
    library.layout.cells.insert(id.clone(), cell);
    library.cell_dates.insert(id.clone(), library.dates);
    library.properties.insert(id.clone(), props);
    keep_reachable(&mut library, &id);
    library.summaries = library.layout.inspect().map_err(|e| e.to_string())?;
    let bbox = library.summaries[&id]
        .bbox
        .ok_or("No geometry in assembled top")?;
    check_bounds(die, bbox, "Placed master geometry")?;

    let bytes = library.encode();
    let verified = decode(&bytes).map_err(|e| e.to_string())?;
    // A padded legacy file may now end exactly on a 2048-byte boundary.
    if library.padded && !verified.padded && bytes.len().is_multiple_of(super::LEGACY_BLOCK_BYTES) {
        library.padded = false;
    }
    if verified != library {
        return Err("Assembly changed during GDS round-trip".into());
    }
    Ok(verified)
}
