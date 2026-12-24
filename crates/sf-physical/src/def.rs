//! Strict cross-check of the placement DEF emitted by rtl2gds-backend.
//! It is deliberately not an all-dialect DEF reader.
use super::*;
use std::str::SplitWhitespace;

struct Tokens<'a>(SplitWhitespace<'a>);
impl<'a> Tokens<'a> {
    fn take(&mut self) -> Result<&'a str> {
        self.0
            .next()
            .ok_or_else(|| "Incomplete placement DEF.".to_string())
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        for literal in s.split_whitespace() {
            if self.take()? != literal {
                return Err(format!("DEF mismatch near {literal}."));
            }
        }
        Ok(())
    }
    fn number(&mut self) -> Result<i64> {
        self.take()?
            .parse::<i32>()
            .map(i64::from)
            .map_err(|_| "Invalid DEF integer.".into())
    }
    fn count(&mut self, n: usize) -> Result<()> {
        if self.number()? != n as i64 {
            return Err("DEF count differs from physical design.".into());
        }
        self.expect(";")
    }
    fn point(&mut self) -> Result<[i64; 2]> {
        self.expect("(")?;
        let p = [self.number()?, self.number()?];
        self.expect(")")?;
        Ok(p)
    }
}

pub(super) fn check(text: &str, d: &Design) -> Result<()> {
    let mut t = Tokens(text.split_whitespace());
    t.expect("VERSION 5.8 ; DIVIDERCHAR \"/\" ; BUSBITCHARS \"[]\" ; DESIGN")?;
    t.expect(&d.top)?;
    t.expect("; UNITS DISTANCE MICRONS")?;
    if t.number()? != d.dbu_per_micron {
        return Err("DEF unit mismatch.".into());
    }
    t.expect("; DIEAREA")?;
    let [x, y] = t.point()?;
    let [u, v] = t.point()?;
    if d.die != [x, y, u, v] {
        return Err("DEF die mismatch.".into());
    }
    t.expect(";")?;
    while t.0.clone().next() == Some("ROW") {
        t.take()?;
        t.take()?;
        t.take()?;
        t.number()?;
        t.number()?;
        if !matches!(t.take()?, "N" | "FS") {
            return Err("Unsupported row orientation.".into());
        }
        t.expect("DO")?;
        t.number()?;
        t.expect("BY 1 STEP")?;
        t.number()?;
        t.expect("0 ;")?;
    }
    t.expect("COMPONENTS")?;
    t.count(d.instances.len())?;
    let mut inst: BTreeMap<_, _> = d.instances.iter().map(|i| (i.name.as_str(), i)).collect();
    for _ in &d.instances {
        t.expect("-")?;
        let i = inst
            .remove(t.take()?)
            .ok_or("Unknown or repeated DEF instance.")?;
        t.expect(&i.master)?;
        t.expect("+ PLACED")?;
        if t.point()? != [i.x, i.y] {
            return Err(format!("Placement changed for {}.", i.name));
        }
        t.expect(&i.orient)?;
        t.expect(";")?;
    }
    let mut ports = BTreeMap::new();
    let mut nets = BTreeMap::new();
    let mut terminals = BTreeSet::new();
    for net in &d.nets {
        let mut row = BTreeSet::new();
        if !valid_name(&net.name) || net.terminals.len() < 2 {
            return Err("Invalid signal net.".into());
        }
        for pin in &net.terminals {
            if !valid_name(&pin.pin) || pin.instance.as_deref() == Some("PIN") {
                return Err("Bad terminal identifier.".into());
            }
            let key = (pin.instance.as_deref().unwrap_or("PIN"), pin.pin.as_str());
            if !terminals.insert(key) {
                return Err("Repeated pin across nets.".into());
            }
            row.insert(key);
            if pin.instance.is_none() {
                ports.insert(pin.pin.as_str(), (net.name.as_str(), pin));
            }
        }
        if nets.insert(net.name.as_str(), row).is_some() {
            return Err("Duplicate network.".into());
        }
    }
    t.expect("END COMPONENTS PINS")?;
    t.count(ports.len())?;
    for _ in 0..ports.len() {
        t.expect("-")?;
        let (net, pin) = ports.remove(t.take()?).ok_or("DEF port mismatch.")?;
        t.expect("+ NET")?;
        t.expect(net)?;
        t.expect("+ DIRECTION")?;
        if !matches!(t.take()?, "INPUT" | "OUTPUT") {
            return Err("Unexpected IO direction.".into());
        }
        t.expect("+ USE SIGNAL + LAYER")?;
        t.expect(&pin.layer)?;
        let [l, b] = t.point()?;
        let [r, u] = t.point()?;
        t.expect("+ FIXED")?;
        let [x, y] = t.point()?;
        t.expect("N ;")?;
        if pin.rect != [x + l, y + b, x + r, y + u] {
            return Err(format!("Port {} moved from its DEF position.", pin.pin));
        }
    }
    t.expect("END PINS NETS")?;
    t.count(nets.len())?;
    for _ in &d.nets {
        t.expect("-")?;
        let mut expected = nets.remove(t.take()?).ok_or("Unexpected DEF net.")?;
        while t.0.clone().next() == Some("(") {
            t.take()?;
            if !expected.remove(&(t.take()?, t.take()?)) {
                return Err("Pin-to-net assignment mismatch.".into());
            }
            t.expect(")")?;
        }
        if !expected.is_empty() {
            return Err("Incomplete DEF net.".into());
        }
        t.expect("+ USE SIGNAL ;")?;
    }
    t.expect("END NETS END DESIGN")?;
    if t.0.next().is_some() {
        return Err("Unexpected trailing DEF data.".into());
    }
    Ok(())
}
