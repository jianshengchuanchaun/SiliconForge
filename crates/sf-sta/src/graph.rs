//! Construct one driver and all sink loads per scalar signal. Sequential
//! boundaries launch from CLK and terminate at D, so only real combinational
//! cycles prevent topological sorting.
use super::{Design, Map, Result, model::Library};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeSet, VecDeque};

#[derive(Deserialize)]
struct Build {
    top: String,
    dbu_per_micron: u64,
    mapped_sha256: String,
    wires: Vec<Wire>,
    instances: Vec<Placement>,
}
#[derive(Deserialize)]
struct Placement {
    name: String,
    master: String,
    role: String,
}
#[derive(Deserialize)]
struct Wire {
    net: String,
    kind: String,
    rect: [i32; 4],
}

#[derive(Default)]
pub(super) struct Load {
    pub pins_ff: f64,
    pub length_um: f64,
    pub total_ff: f64,
}

pub(super) struct Graph {
    pub order: Vec<usize>,
    pub loads: Map<Load>,
    pub clock: Option<String>,
}
impl Graph {
    pub fn new(d: &Design, b: &Value, lib: &Library) -> Result<Self> {
        let b: Build = Build::deserialize(b).map_err(|e| format!("Invalid timing build: {e}"))?;
        if d.top != b.top
            || b.mapped_sha256 != d.mapped_sha256
            || d.mapped_sha256.len() != 64
            || b.dbu_per_micron == 0
            || b.dbu_per_micron > 1_000_000
            || d.inputs.is_empty()
            || d.outputs.is_empty()
            || d.instances.is_empty()
            || d.instances.len() > 65536
        {
            return Err("Timing needs matching logical and routed designs".into());
        }
        let mut active = Map::new();
        for i in b.instances.into_iter().filter(|i| i.role == "active") {
            if active.insert(i.name, i.master).is_some() {
                return Err("Repeated placed instance".into());
            }
        }
        let mut loads = Map::new();
        let mut clock = None;
        let mut clock_nets = BTreeSet::new();
        let mut drivers = Map::new();
        for p in &d.inputs {
            if p.is_empty() || drivers.insert(p.clone(), None).is_some() {
                return Err("Duplicate input port".into());
            }
            loads.insert(p.clone(), Load::default());
        }
        for (idx, g) in d.instances.iter().enumerate() {
            let c = lib
                .cells
                .get(&g.master)
                .ok_or_else(|| format!("No timing model for {}", g.master))?;
            if c.kind != g.kind
                || active.remove(&g.name).as_ref() != Some(&g.master)
                || g.pins.len() != c.inputs.len() + 1
                || !g.pins.contains_key(&c.output)
                || !c.inputs.keys().all(|p| g.pins.contains_key(p))
            {
                return Err(format!("Pin, cell, or placement mismatch on {}", g.name));
            }
            let output = &g.pins[&c.output];
            if output.is_empty() || drivers.insert(output.clone(), Some(idx)).is_some() {
                return Err(format!("Multiple drivers on {output}"));
            }
            loads.insert(output.clone(), Load::default());
        }
        for g in &d.instances {
            let Some(k) = &lib.cells[&g.master].clock else {
                continue;
            };
            let mut net = &g.pins[k];
            let mut depth = 0;
            while let Some(Some(src)) = drivers.get(net) {
                let driver = &d.instances[*src];
                let inputs = &lib.cells[&driver.master].inputs;
                if depth == 32 || driver.kind != "INV" || inputs.len() != 1 {
                    return Err("Expected a primary clock or paired clock inverters".into());
                }
                depth += 1;
                clock_nets.insert(net);
                net = &driver.pins[inputs.keys().next().unwrap()];
            }
            if depth % 2 != 0 || d.clock.as_ref() != Some(net) || !d.inputs.contains(net) {
                return Err("Expected a positive-phase primary clock".into());
            }
            clock_nets.insert(net);
            clock = Some(net.clone());
        }
        if !active.is_empty() || clock != d.clock {
            return Err("Unmatched active cells or clock".into());
        }
        let mut incoming = vec![0; d.instances.len()];
        let mut followers = vec![Vec::new(); d.instances.len()];
        for (idx, g) in d.instances.iter().enumerate() {
            let c = &lib.cells[&g.master];
            for (p, cap) in &c.inputs {
                let net = &g.pins[p];
                if clock_nets.contains(net)
                    && c.clock.as_ref() != Some(p)
                    && !clock_nets.contains(&g.pins[&c.output])
                {
                    return Err("Clock used as logic data".into());
                }
                loads
                    .get_mut(net)
                    .ok_or_else(|| format!("Undriven {net}"))?
                    .pins_ff += cap;
                if c.data.as_ref() != Some(p)
                    && let Some(source) = drivers[net]
                {
                    incoming[idx] += 1;
                    followers[source].push(idx);
                }
            }
        }
        if d.outputs.iter().collect::<BTreeSet<_>>().len() != d.outputs.len()
            || d.outputs
                .iter()
                .any(|p| !drivers.get(p).is_some_and(Option::is_some))
        {
            return Err("Output port missing a unique gate driver".into());
        }
        for wire in b.wires {
            if wire.kind == "via" {
                continue;
            }
            if let Some(load) = loads.get_mut(&wire.net) {
                let [x, y, r, t] = wire.rect;
                if r <= x || t <= y {
                    return Err("Invalid timing geometry".into());
                }
                load.length_um +=
                    f64::from(x.abs_diff(r).max(y.abs_diff(t))) / b.dbu_per_micron as f64;
            }
        }
        for (name, load) in &mut loads {
            if load.length_um == 0. {
                return Err(format!("No routed wire on {name}"));
            }
            load.total_ff = load.pins_ff + lib.wire_ff_per_um * load.length_um;
        }
        let mut queue: VecDeque<_> = incoming
            .iter()
            .enumerate()
            .filter_map(|(i, &n)| (n == 0).then_some(i))
            .collect();
        let mut order = Vec::new();
        while let Some(i) = queue.pop_front() {
            order.push(i);
            for &next in &followers[i] {
                incoming[next] -= 1;
                if incoming[next] == 0 {
                    queue.push_back(next)
                }
            }
        }
        if order.len() != d.instances.len() {
            return Err("Combinational cycle in timing graph".into());
        }
        Ok(Self {
            order,
            loads,
            clock,
        })
    }
}
