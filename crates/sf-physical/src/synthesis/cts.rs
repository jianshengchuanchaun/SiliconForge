//! Bounded fanout trees after technology mapping. Each level contains two
//! physical inverters. Explicitly collapse the generated logic and check
//! every original pin before replacing the mapped Verilog.
use super::*;

const GATE_BUDGET: usize = 65536;
pub(crate) fn insert_buffered(
    s: &mut Value,
    config: &[u8],
    limit: usize,
    delays: &BTreeMap<String, usize>,
    signal_fanout: usize,
    repeater_master: Option<&str>,
    repair: (bool, &[String]),
) -> Result<()> {
    if !(2..=64).contains(&signal_fanout) {
        return Err("Signal fanout must be in 2..64".into());
    }
    implement(
        s,
        config,
        limit,
        delays,
        Some(signal_fanout),
        repeater_master,
        repair,
    )
}

pub(crate) fn insert(
    s: &mut Value,
    config: &[u8],
    limit: usize,
    delays: &BTreeMap<String, usize>,
) -> Result<()> {
    implement(s, config, limit, delays, None, None, (false, &[]))
}

#[derive(Default)]
struct Tree {
    levels: usize,
    branches: Vec<Value>,
    groups: Vec<Value>,
}

struct Network<'a> {
    builder: mapping::Builder<'a>,
    wires: BTreeSet<String>,
    gates: Vec<Instance>,
    cts: usize,
    pairs: usize,
    repeater: Option<String>,
    source_repeaters: bool,
    repeat_nets: BTreeSet<String>,
    inputs: BTreeSet<String>,
}

impl Network<'_> {
    fn check_budget(&self, count: usize) -> Result<()> {
        if self.gates.len() + self.builder.instances.len() + count > GATE_BUDGET {
            return Err("Buffered design exceeds gate budget".into());
        }
        Ok(())
    }
    fn invert(&mut self, tag: &str, input: &str) -> String {
        let net = self.builder.invert(tag, input);
        self.wires.insert(net.clone());
        net
    }
    /// Split the ordered pin list into nearly equal adjacent groups. Distribute
    /// those groups recursively until the root also meets its fanout bound.
    fn distribute(
        &mut self,
        root: &str,
        loads: &[(usize, String)],
        limit: usize,
        clock: bool,
    ) -> Result<Tree> {
        if loads.is_empty() {
            return Err("Buffer tree needs sinks".into());
        }
        let mut sizes = vec![loads.len().div_ceil(limit)];
        // Branches reach across whole row panels and therefore have much
        // larger wire loads than local leaves. Keep their load count small.
        let branch_limit = if self.source_repeaters {
            limit.min(4)
        } else {
            limit
        };
        while *sizes.last().unwrap() > branch_limit {
            sizes.push(sizes.last().unwrap().div_ceil(branch_limit));
        }
        sizes.reverse();
        // Isolate the original cell from the long wire to the first group of
        // repeaters. The placer can locate this pair beside its single source.
        // Primary inputs have no on-chip source to anchor such a pair.
        let source_pair = !clock
            && (self.source_repeaters || self.repeat_nets.contains(root))
            && !self.inputs.contains(root);
        if source_pair && loads.len() > limit {
            sizes.insert(0, 1);
        }
        self.check_budget(2 * sizes.iter().sum::<usize>())?;
        let mut tree = Tree {
            levels: sizes.len(),
            ..Default::default()
        };
        let mut previous = Vec::<Value>::new();
        for (layer, &width) in sizes.iter().enumerate() {
            let leaf = layer + 1 == sizes.len();
            let mut row = Vec::with_capacity(width);
            let mut parent = 0;
            for index in 0..width {
                let input = if layer == 0 {
                    root.to_owned()
                } else {
                    while index >= (parent + 1) * width / previous.len() {
                        parent += 1
                    }
                    previous[parent]["output"].as_str().unwrap().to_owned()
                };
                let tag = if clock {
                    let id = self.cts;
                    self.cts += 1;
                    format!("cts_{id}")
                } else {
                    let id = self.pairs;
                    self.pairs += 1;
                    if source_pair && layer == 0 {
                        format!("src_{id}")
                    } else {
                        format!("buf_{id}")
                    }
                };
                let mid = self.invert(&format!("{tag}_n"), &input);
                let out = self.invert(&format!("{tag}_p"), &mid);
                let k = self.builder.instances.len();
                if let Some(master) = &self.repeater {
                    self.builder.instances[k - 1].master.clone_from(master);
                }
                let a = &self.builder.instances[k - 2].name;
                let b = &self.builder.instances[k - 1].name;
                if layer > 0 {
                    previous[parent]["sinks"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(a));
                }
                let mut names = vec![];
                if leaf {
                    let start = index * loads.len() / width;
                    let end = (index + 1) * loads.len() / width;
                    for (idx, pin) in &loads[start..end] {
                        let gate = &mut self.gates[*idx];
                        let net = gate.pins.get_mut(pin).ok_or("Unknown sink pin")?;
                        if net != root {
                            return Err("Stale tree sink".into());
                        }
                        net.clone_from(&out);
                        names.push(gate.name.clone());
                    }
                }
                row.push(json!({"root":root,"level":layer+1,"leaf":leaf,"input":input,"intermediate":mid,"output":out,
                    "drivers":[a,b],"sinks":names}));
            }
            tree.branches.append(&mut previous);
            previous = row;
        }
        tree.groups = previous;
        Ok(tree)
    }
    /// Use the same register-local connectivity criterion as the panel placer.
    /// Exclude the control nets being split, which would confuse distant banks.
    fn register_owners(&self, fanout: usize) -> Vec<Option<usize>> {
        let mut owner = vec![None; self.gates.len()];
        let mut pending = std::collections::VecDeque::new();
        let mut adjacent = BTreeMap::<_, Vec<usize>>::new();
        for (index, g) in self.gates.iter().enumerate() {
            if g.kind == Kind::Dff {
                owner[index] = Some(index);
                pending.push_back(index);
            }
            for net in g.pins.values() {
                if !net.starts_with("sf_cts_") && !net.starts_with("sf_buf_") {
                    adjacent.entry(net).or_default().push(index);
                }
            }
        }
        while let Some(i) = pending.pop_front() {
            for net in self.gates[i].pins.values() {
                if let Some(neighbors) = adjacent.get(net)
                    && neighbors.len() <= 8.min(fanout + 1)
                {
                    for &j in neighbors {
                        if owner[j].is_none() {
                            owner[j] = owner[i];
                            pending.push_back(j);
                        }
                    }
                }
            }
        }
        owner
    }

    fn signals(&mut self, clock_pin: &str, limit: usize) -> Result<Vec<Value>> {
        // Count mapped input pins, never drivers, including both pins of tied NANDs.
        let mut nets = BTreeMap::<String, Vec<(usize, String)>>::new();
        for (i, g) in self.gates.iter().enumerate() {
            let cell = &self.builder.cells.cells[&g.kind];
            for logical in ["A", "B", "D"] {
                if let Some(p) = cell.pins.get(logical) {
                    if g.kind == Kind::Dff && p == clock_pin {
                        return Err("Aliased data and clock".into());
                    }
                    let net = g.pins.get(p).ok_or("Missing mapped input")?;
                    nets.entry(net.clone()).or_default().push((i, p.clone()));
                }
            }
        }
        let mut out = vec![];
        if self.repeat_nets.iter().any(|net| !nets.contains_key(net)) {
            return Err("Selected repeater requires a mapped load".into());
        }
        let owners = self.source_repeaters.then(|| self.register_owners(limit));
        for (root, mut pins) in nets {
            if pins.len() > limit || self.repeat_nets.contains(&root) {
                if let Some(order) = &owners {
                    pins.sort_by_key(|(i, _)| (order[*i], *i));
                }
                let mut tree = self.distribute(&root, &pins, limit, false)?;
                out.append(&mut tree.branches);
                out.append(&mut tree.groups);
            }
        }
        Ok(out)
    }
    fn prove(&self, old: &[Instance], clock_pin: &str, depth: usize) -> Result<()> {
        let inv = &self.builder.cells.cells[&Kind::Inv].pins;
        let mut drivers = BTreeMap::new();
        for g in &self.builder.instances {
            if g.kind != Kind::Inv
                || drivers
                    .insert(&g.pins[&inv["Y"]], &g.pins[&inv["A"]])
                    .is_some()
            {
                return Err("Invalid or multiply driven repeater".into());
            }
        }
        for (original, gate) in old.iter().zip(&self.gates) {
            for (pin, net) in &gate.pins {
                let mut source = net;
                let mut n = 0;
                while let Some(input) = drivers.get(source) {
                    n += 1;
                    if n > 96 {
                        return Err("Excessive buffer depth or cycle".into());
                    }
                    source = input;
                }
                if original.pins.get(pin) != Some(source)
                    || n % 2 != 0
                    || (gate.kind == Kind::Dff && pin == clock_pin && n != depth)
                {
                    return Err(format!(
                        "Invalid repeater polarity or source on {}/{}",
                        gate.name, pin
                    ));
                }
            }
        }
        Ok(())
    }
}

fn implement(
    s: &mut Value,
    config: &[u8],
    limit: usize,
    delays: &BTreeMap<String, usize>,
    signals: Option<usize>,
    repeater_master: Option<&str>,
    (source_repeaters, repeat_nets): (bool, &[String]),
) -> Result<()> {
    let map: Map = json_input(config)?;
    map.validate()?;
    if (source_repeaters || !repeat_nets.is_empty()) && repeater_master.is_none() {
        return Err("Source repeaters need a sized inverter".into());
    }
    if let Some(master) = repeater_master
        && (!elaborate::identifier(master)
            || map
                .cells
                .iter()
                .any(|(kind, c)| *kind != Kind::Inv && c.master == master))
    {
        return Err("Expected a pin-compatible inverter master".into());
    }
    if !(2..=64).contains(&limit) || s.get("cts").is_some() || !map.cells.contains_key(&Kind::Inv) {
        return Err("CTS requires INV cells and a leaf fanout of 2..64".into());
    }
    let clock = s["clock"]
        .as_str()
        .ok_or("Clocked RTL required for CTS")?
        .to_owned();
    let ck = &map.cells.get(&Kind::Dff).ok_or("CTS requires DFF")?.pins["CLK"];
    let inputs: Vec<String> =
        serde_json::from_value(s["inputs"].clone()).map_err(|e| e.to_string())?;
    let outputs: Vec<String> =
        serde_json::from_value(s["outputs"].clone()).map_err(|e| e.to_string())?;
    let wires: BTreeSet<String> =
        serde_json::from_value(s["wires"].clone()).map_err(|e| e.to_string())?;
    let selected: BTreeSet<_> = repeat_nets.iter().cloned().collect();
    if selected.len() != repeat_nets.len() || !selected.is_subset(&wires) {
        return Err("repeat_nets requires unique original internal signal names".into());
    }
    let gates: Vec<Instance> =
        serde_json::from_value(s["instances"].clone()).map_err(|e| e.to_string())?;
    let mut sinks = vec![];
    let mut names: BTreeSet<String> = inputs
        .iter()
        .chain(&outputs)
        .chain(&wires)
        .cloned()
        .collect();
    for (i, g) in gates.iter().enumerate() {
        names.insert(g.name.clone());
        if g.kind == Kind::Dff {
            if g.pins.get(ck) != Some(&clock) {
                return Err("Expected a single positive primary clock".into());
            }
            sinks.push((i, ck.clone()));
        }
        if g.pins
            .iter()
            .any(|(pin, v)| v == &clock && (g.kind != Kind::Dff || pin != ck))
        {
            return Err("Clock is also used as data".into());
        }
    }
    if !inputs.contains(&clock) || (signals.is_none() && sinks.len() > limit * limit) {
        return Err("Clock fanout exceeds the two-level topology. Configure signal_fanout for multilevel CTS.".into());
    }
    let old = gates.clone();
    let mut n = Network {
        builder: mapping::Builder {
            cells: &map,
            instances: vec![],
            names,
            bit: None,
        },
        wires,
        gates,
        cts: 0,
        pairs: 0,
        repeater: repeater_master.map(str::to_owned),
        source_repeaters,
        repeat_nets: selected,
        inputs: inputs.iter().cloned().collect(),
    };
    let tree = n.distribute(&clock, &sinks, limit, true)?;
    let clock_count = n.builder.instances.len();
    let mut chains = vec![];
    // A D endpoint is a precise sink. Other consumers of the same signal
    // must never be attached to its delay chain.
    let d_pin = &map.cells[&Kind::Dff].pins["D"];
    let destinations: BTreeMap<_, _> = sinks
        .iter()
        .map(|(i, _)| (format!("pin:{}/{}", n.gates[*i].name, d_pin), *i))
        .collect();
    for (port, pairs) in delays {
        if let Some(&index) = destinations.get(port) {
            if !(1..=16).contains(pairs) {
                return Err("Expected 1..16 inverter pairs on the D endpoint".into());
            }
            let start = n.gates[index].pins[d_pin].clone();
            n.check_budget(2 * pairs)?;
            let mut tail = start.clone();
            for i in 0..2 * pairs {
                tail = n.invert(&format!("hold_{}_{i}", chains.len()), &tail);
            }
            n.gates[index].pins.insert(d_pin.clone(), tail.clone());
            chains
                .push(json!({"endpoint":port,"input":start,"pairs":pairs,"output":tail,"loads":1}));
            continue;
        }
        if !inputs.contains(port) || port == &clock || !(1..=16).contains(pairs) {
            return Err("Expected 1..16 inverter pairs on a data input".into());
        }
        n.check_budget(2 * pairs)?;
        let mut tail = port.clone();
        for i in 0..2 * pairs {
            tail = n.invert(&format!("hold_{}_{i}", chains.len()), &tail);
        }
        let mut loads = 0;
        for g in &mut n.gates {
            for net in g.pins.values_mut() {
                if net == port {
                    net.clone_from(&tail);
                    loads += 1;
                }
            }
        }
        if loads == 0 {
            return Err("Unused hold chain".into());
        }
        chains.push(json!({"input":port,"pairs":pairs,"output":tail,"loads":loads}));
    }
    let hold = n.builder.instances.len() - clock_count;
    let signal_groups = if let Some(max) = signals {
        n.signals(ck, max)?
    } else {
        vec![]
    };
    let depth = tree.levels * 2;
    n.prove(&old, ck, depth)?;
    let count = n.builder.instances.len();
    n.builder.instances.append(&mut n.gates);
    let mapped = mapping::render(
        s["top"].as_str().ok_or("Missing top")?,
        &inputs,
        &outputs,
        &n.builder.instances,
        &n.wires,
    );
    s["cts"] = json!({"schema":"siliconforge.cts.v1","method":"balanced_fanout_inverter_pairs","depth":depth,
        "root":clock,"fanout_limit":limit,"sinks":sinks.len(),"groups":tree.groups,"buffers":clock_count,
        "input_mapped_sha256":s["mapped_sha256"],"clock_polarity_verified":true,"hold_chains":chains,"hold_inverters":hold});
    if let Some(max) = signals {
        if !repeat_nets.is_empty() {
            s["cts"]["repeat_nets"] = json!(n.repeat_nets);
        }
        if source_repeaters {
            s["cts"]["source_repeaters"] = json!(true);
            s["cts"]["branch_fanout_limit"] = json!(limit.min(4));
            s["cts"]["signal_branch_fanout_limit"] = json!(max.min(4));
            s["cts"]["signal_grouping"] = json!("nearest_register");
        }
        s["cts"]["branches"] = json!(tree.branches);
        s["cts"]["signal_groups"] = json!(signal_groups);
        s["cts"]["signal_fanout"] = json!(max);
        if let Some(master) = repeater_master {
            s["cts"]["repeater_master"] = json!(master);
        }
        s["cts"]["signal_inverters"] = json!(count - clock_count - hold);
        s["cts"]["data_polarity_verified"] = json!(true);
    }
    s["instances"] = json!(n.builder.instances);
    s["counts"]["INV"] = json!(s["counts"]["INV"].as_u64().unwrap_or_default() + count as u64);
    s["wires"] = json!(n.wires);
    s["mapped_sha256"] = json!(digest(mapped.as_bytes()));
    s["mapped_verilog"] = json!(mapped);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    const CFG: &[u8] = include_bytes!("../../../../examples/counter/map.json");
    #[test]
    fn balances_each_bank_and_preserves_polarity() {
        let mut s = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            CFG,
        )
        .unwrap();
        let n = s["instances"].as_array().unwrap().len();
        insert(&mut s, CFG, 3, &BTreeMap::new()).unwrap();
        assert_eq!(s["cts"]["sinks"], 8);
        assert_eq!(s["cts"]["groups"].as_array().unwrap().len(), 3);
        assert_eq!(s["instances"].as_array().unwrap().len(), n + 6);
        assert!(insert(&mut s, CFG, 3, &BTreeMap::new()).is_err());
    }
    #[test]
    fn hold_chains_only_on_declared_data_inputs() {
        let mut s = compile(include_bytes!("../../../../examples/rtl/regfile.v"), CFG).unwrap();
        for (port, pairs) in [("clk", 1), ("absent", 1), ("wdata0", 0), ("wdata0", 17)] {
            assert!(insert(&mut s, CFG, 4, &BTreeMap::from([(port.to_string(), pairs)])).is_err());
        }
        let before = s["mapped_sha256"].clone();
        insert(&mut s, CFG, 4, &BTreeMap::from([("wdata0".into(), 3)])).unwrap();
        assert_eq!(s["cts"]["input_mapped_sha256"], before);
        assert_eq!(s["cts"]["hold_inverters"], 6);
        assert_eq!(s["cts"]["hold_chains"][0]["input"], "wdata0");
    }
    #[test]
    fn hold_chain_changes_exactly_one_register_data_pin() {
        let src = compile(include_bytes!("../../../../examples/rtl/regfile.v"), CFG).unwrap();
        let gates = src["instances"].as_array().unwrap();
        let chosen = gates.iter().find(|g| g["kind"] == "DFF").unwrap();
        let name = chosen["name"].as_str().unwrap();
        let m: Map = json_input(CFG).unwrap();
        let pin = &m.cells[&Kind::Dff].pins["D"];
        let endpoint = format!("pin:{name}/{pin}");
        for bad in [
            format!("pin:{name}/CLK"),
            format!("pin:{name}/Q"),
            "pin:unknown/D".to_owned(),
        ] {
            assert!(insert(&mut src.clone(), CFG, 4, &BTreeMap::from([(bad, 2)])).is_err());
        }
        let mut new = src.clone();
        insert(&mut new, CFG, 4, &BTreeMap::from([(endpoint.clone(), 3)])).unwrap();
        assert_eq!(new["cts"]["hold_inverters"], 6);
        let chain = &new["cts"]["hold_chains"][0];
        assert_eq!(chain["endpoint"], endpoint);
        assert_eq!(chain["input"], chosen["pins"][pin]);
        for gate in gates.iter().filter(|g| g["kind"] == "DFF") {
            let next = new["instances"]
                .as_array()
                .unwrap()
                .iter()
                .find(|g| g["name"] == gate["name"])
                .unwrap();
            assert_eq!(
                next["pins"][pin],
                if gate["name"] == name {
                    chain["output"].clone()
                } else {
                    gate["pins"][pin].clone()
                }
            );
        }
    }

    #[test]
    fn rejects_abnormal_clock_or_insufficient_fanout() {
        let mut s = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            CFG,
        )
        .unwrap();
        assert!(insert(&mut s, CFG, 2, &BTreeMap::new()).is_err());
        s["clock"] = json!("invalid");
        assert!(insert(&mut s, CFG, 8, &BTreeMap::new()).is_err());
    }
    #[test]
    fn multilevel_buffers_preserve_all_original_data_and_clock_polarities() {
        let mut s = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            CFG,
        )
        .unwrap();
        let old = s.clone();
        let data = BTreeMap::from([("rst".to_owned(), 1)]);
        insert_buffered(&mut s, CFG, 2, &data, 2, Some("LARGE_INV"), (true, &[])).unwrap();
        let tree = &s["cts"];
        assert_eq!(tree["depth"], 4);
        assert_eq!(tree["branches"].as_array().unwrap().len(), 2);
        assert_eq!(tree["groups"].as_array().unwrap().len(), 4);
        assert_eq!(tree["buffers"], 12);
        assert_eq!(tree["input_mapped_sha256"], old["mapped_sha256"]);
        assert!(tree["signal_inverters"].as_u64().unwrap() > 0);
        for name in ["groups", "branches", "signal_groups"] {
            for branch in tree[name].as_array().unwrap() {
                assert!((1..=2).contains(&branch["sinks"].as_array().unwrap().len()));
            }
        }
        let gates = s["instances"].as_array().unwrap();
        let orig = old["instances"].as_array().unwrap();
        let (buffers, modified) = gates.split_at(gates.len() - orig.len());
        let mut driver = BTreeMap::new();
        for g in buffers {
            assert_eq!(g["kind"], "INV");
            let drive = g["name"].as_str().unwrap().ends_with("_p");
            assert_eq!(g["master"] == "LARGE_INV", drive);
            driver.insert(
                g["pins"]["Y"].as_str().unwrap(),
                g["pins"]["A"].as_str().unwrap(),
            );
        }
        for (g, was) in modified.iter().zip(orig) {
            assert_eq!(g["name"], was["name"]);
            assert_eq!(g["master"], was["master"]);
            for (pin, net) in g["pins"].as_object().unwrap() {
                let mut n = net.as_str().unwrap();
                let mut depth = 0;
                while let Some(source) = driver.get(n) {
                    n = source;
                    depth += 1;
                    assert!(depth <= 12)
                }
                assert_eq!(n, was["pins"][pin]);
                assert_eq!(depth % 2, 0);
                if n == "clk" {
                    assert_eq!(depth, 4)
                }
            }
        }
    }
    #[test]
    fn targeted_repeaters_require_real_unique_internal_nets() {
        let mut s = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            CFG,
        )
        .unwrap();
        let old = s.clone();
        let chosen = s["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["kind"] == "DFF")
            .unwrap()["pins"]["D"]
            .as_str()
            .unwrap()
            .to_owned();
        for bad in [
            vec!["clk".to_owned()],
            vec!["absent".to_owned()],
            vec![chosen.clone(), chosen.clone()],
        ] {
            assert!(
                insert_buffered(
                    &mut s,
                    CFG,
                    4,
                    &BTreeMap::new(),
                    32,
                    Some("INV_LARGE"),
                    (false, &bad)
                )
                .is_err()
            );
            assert_eq!(s, old);
        }
        let names = vec![chosen.clone()];
        insert_buffered(
            &mut s,
            CFG,
            4,
            &BTreeMap::new(),
            32,
            Some("INV_LARGE"),
            (false, &names),
        )
        .unwrap();
        let tree = &s["cts"];
        assert_eq!(tree["repeat_nets"], json!(names));
        assert_eq!(tree["signal_inverters"], 2);
        assert_eq!(tree["signal_groups"][0]["input"], chosen);
        assert_eq!(tree["signal_groups"][0]["drivers"][1], "u_src_0_p");
        assert_eq!(tree["signal_groups"][0]["leaf"], true);
        assert_eq!(tree["input_mapped_sha256"], old["mapped_sha256"]);
    }
    #[test]
    fn invalid_repeater_or_signal_fanout_is_atomic() {
        let mut s = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            CFG,
        )
        .unwrap();
        let old = s.clone();
        for (fanout, master) in [
            (1, None),
            (65, None),
            (4, Some("AND2_X1")),
            (4, Some("bad name")),
        ] {
            assert!(
                insert_buffered(
                    &mut s,
                    CFG,
                    3,
                    &BTreeMap::new(),
                    fanout,
                    master,
                    (false, &[])
                )
                .is_err()
            );
            assert_eq!(s, old);
        }
    }
}
