//! Explicit state and its simultaneous updates. A register is a source for
//! the current cycle and a distinct assignment slot for its next value.
use super::*;

pub(super) struct Clocked {
    pub clock: String,
    pub reset: String,
    pub state: Vec<(String, usize)>,
    pub q: Vec<String>,
    pub d: Vec<String>,
}

pub(super) fn parse<'a>(
    t: &mut Tokens<'a>,
    ports: &mut Symbols,
    signals: &Symbols,
    outputs: &mut Vec<usize>,
    drivers: &mut BTreeMap<String, Tokens<'a>>,
    state: Vec<(String, usize)>,
) -> Result<Option<Clocked>> {
    if state.is_empty() {
        return Ok(None);
    }
    let start: usize = ports.values().map(|v| v.1).sum();
    if !t.eat("always") {
        t.need("always_ff")?;
    }
    t.need("@")?;
    t.need("(")?;
    t.need("posedge")?;
    let clock = t.name()?;
    t.need(")")?;
    let block = t.eat("begin");
    t.need("if")?;
    t.need("(")?;
    let reset = t.name()?;
    t.need(")")?;
    if ports.get(&reset).map(|v| v.1) != Some(1)
        || ports.remove(&clock).map(|v| v.1) != Some(1)
        || clock == reset
    {
        return Err("Expected distinct scalar clock and synchronous reset inputs".into());
    }
    let mut clear = BTreeSet::new();
    let mut q = vec![];
    let mut d = vec![];
    for (reg, width) in &state {
        outputs.push(signals[reg].0);
        ports.insert(reg.clone(), (start + q.len(), *width));
        clear.insert(reg.clone());
        for _ in 0..*width {
            q.push(format!("sf_q{}", q.len()));
            d.push(format!("sf_d{}", d.len()));
        }
    }
    if q.len() > 4096 {
        return Err("At most 4096 explicit state bits".into());
    }
    t.need("begin")?;
    while !t.eat("end") {
        let id = t.name()?;
        t.need("<=")?;
        if !clear.remove(&id) || elaborate::literal(t.take()?)? != 0 {
            return Err("Expected one zero reset for each register".into());
        }
        t.need(";")?;
    }
    if !clear.is_empty() {
        return Err("Missing register reset".into());
    }
    t.need("else")?;
    t.need("begin")?;
    while !t.eat("end") {
        let id = t.name()?;
        t.need("<=")?;
        if !state.iter().any(|(reg, _)| *reg == id) || drivers.insert(id, t.rhs()?).is_some() {
            return Err("Bad or duplicate register assignment".into());
        }
        t.need(";")?;
    }
    if block {
        t.need("end")?;
    }
    Ok(Some(Clocked {
        clock,
        reset,
        state,
        q,
        d,
    }))
}

impl Clocked {
    pub fn append(
        &self,
        inputs: &mut Vec<String>,
        outputs: &mut Vec<String>,
        names: &mut BTreeSet<String>,
        map: &Map,
    ) -> Result<()> {
        let dff = map
            .cells
            .get(&Kind::Dff)
            .ok_or("A clocked module needs a DFF mapping")?;
        if dff.pins.contains_key("QN") {
            return Err("Only single-output DFFs are supported for explicit state".into());
        }
        if !inputs.contains(&self.clock)
            || !inputs.contains(&self.reset)
            || self
                .q
                .iter()
                .chain(&self.d)
                .any(|n| !names.insert(n.clone()))
        {
            return Err("Invalid clock/reset or internal state name conflict".into());
        }
        inputs.extend_from_slice(&self.q);
        outputs.extend_from_slice(&self.d);
        Ok(())
    }

    pub fn check(&self, instances: &[Instance], map: &Map) -> Result<()> {
        if instances.len() != self.q.len() {
            return Err("Incorrect register count".into());
        }
        let cell = &map.cells[&Kind::Dff];
        for (i, inst) in instances.iter().enumerate() {
            if inst.kind != Kind::Dff
                || inst.master != cell.master
                || inst.pins.len() != 3
                || [("D", &self.d[i]), ("Q", &self.q[i]), ("CLK", &self.clock)]
                    .into_iter()
                    .any(|(key, n)| inst.pins.get(&cell.pins[key]) != Some(n))
            {
                return Err(format!("Incorrect mapped register pins for bit {i}"));
            }
        }
        Ok(())
    }
}
