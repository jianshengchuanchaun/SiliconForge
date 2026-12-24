//! Evaluate emitted connections through physical pin names. No carry or
//! per-bit equation from the mapper participates in this simulation.
use super::{BTreeMap, BTreeSet, Counter, Instance, Kind, Map, Result};
use Kind::*;

fn drive(known: &mut [bool], id: usize) -> Result<()> {
    if std::mem::replace(&mut known[id], true) {
        return Err("Multiple mapped drivers.".into());
    }
    Ok(())
}

mod symbolic;

pub(super) fn counter(c: &Counter, map: &Map, instances: &[Instance]) -> Result<usize> {
    let mut ids = BTreeMap::new();
    for net in [&c.clock, &c.reset]
        .into_iter()
        .chain(&c.outputs)
        .chain(instances.iter().flat_map(|i| i.pins.values()))
    {
        let n = ids.len();
        ids.entry(net).or_insert(n);
    }
    let mut known = vec![false; ids.len()];
    let mut loads = vec![false; ids.len()];
    let clk = ids[&c.clock];
    let rst = ids[&c.reset];
    drive(&mut known, clk)?;
    drive(&mut known, rst)?;
    let mut names = BTreeSet::new();
    let mut registers = Vec::new();
    let mut gates = Vec::new();
    for inst in instances {
        let cell = map
            .cells
            .get(&inst.kind)
            .ok_or("Unknown mapped function.")?;
        if inst.master != cell.master
            || cell.pins.len() != inst.pins.len()
            || !names.insert(&inst.name)
            || ids.contains_key(&inst.name)
        {
            return Err("Conflicting instance or master.".into());
        }
        let pin = |key: &str| -> Result<usize> {
            let net = inst
                .pins
                .get(&cell.pins[key])
                .ok_or("Missing physical pin.")?;
            Ok(ids[net])
        };
        if inst.kind == Dff {
            let (q, d) = (pin("Q")?, pin("D")?);
            let bit = c
                .outputs
                .iter()
                .position(|n| ids[n] == q)
                .ok_or("Unbound state bit.")?;
            if pin("CLK")? != clk || inst.bit != Some(bit) {
                return Err("Clock or state-bit wiring mismatch.".into());
            }
            drive(&mut known, q)?;
            let qn = cell
                .pins
                .contains_key("QN")
                .then(|| pin("QN"))
                .transpose()?;
            if let Some(n) = qn {
                drive(&mut known, n)?;
            }
            loads[clk] = true;
            loads[q] = true; // primary output
            loads[d] = true;
            registers.push((bit, q, qn, d));
        } else {
            let a = pin("A")?;
            let b = if inst.kind == Inv { a } else { pin("B")? };
            loads[a] = true;
            loads[b] = true;
            gates.push((inst.kind, a, b, pin("Y")?));
        }
    }
    if registers.len() != c.outputs.len() {
        return Err("Missing mapped register.".into());
    }
    for &(_, a, b, y) in &gates {
        if !known[a] || !known[b] || a == clk || b == clk {
            return Err("Undriven, cyclic or clock-dependent data path.".into());
        }
        drive(&mut known, y)?;
    }
    if known.contains(&false) || loads.contains(&false) {
        return Err("A mapped signal has no driver or no load.".into());
    }
    let width = c.outputs.len();
    let modulus = 1u64 << width;
    let states: Vec<u64> = if width <= 16 {
        (0..modulus).collect()
    } else {
        symbolic::prove(ids.len(), rst, &registers, &gates)?;
        let mut directed = BTreeSet::new();
        for i in 0..width {
            let bit = 1u64 << i;
            directed.extend([bit, bit - 1, modulus - bit, modulus - 1 - bit]);
        }
        directed.into_iter().collect()
    };
    let mut values = vec![false; ids.len()];
    for &state in &states {
        for &(bit, q, qn, _) in &registers {
            values[q] = state & (1 << bit) != 0;
            if let Some(n) = qn {
                values[n] = !values[q];
            }
        }
        for reset in [false, true] {
            values[clk] = true;
            values[rst] = reset;
            for &(kind, a, b, y) in &gates {
                let (l, r) = (values[a], values[b]);
                values[y] = match kind {
                    Inv => !l,
                    And2 => l && r,
                    Xor2 => l ^ r,
                    Nand2 => !(l && r),
                    Dff => unreachable!(),
                };
            }
            let mut next = 0;
            for &(bit, _, _, d) in &registers {
                next |= u64::from(values[d]) << bit;
            }
            let expected = if reset { 0 } else { (state + 1) % modulus };
            if next != expected {
                return Err(format!(
                    "Gate mismatch at state {state}, reset={reset}: got {next}, expected {expected}."
                ));
            }
        }
    }
    Ok(states.len() * 2)
}
