//! Bound electrical repairs after CTS. Equivalence families are explicit
//! technology declarations; drive values never replace measured STA tables.
use super::*;

#[derive(Default, Deserialize)]
#[serde(transparent)]
pub(crate) struct Families(#[serde(deserialize_with = "unique")] BTreeMap<Kind, Family>);
#[derive(Deserialize)]
#[serde(transparent)]
struct Family(#[serde(deserialize_with = "unique")] BTreeMap<String, u32>);
#[derive(Default, Deserialize)]
#[serde(transparent)]
pub(crate) struct Outputs(#[serde(deserialize_with = "unique")] BTreeMap<Kind, String>);

impl Outputs {
    /// Match the logical kind in a placed gate to its declared output pin.
    pub(crate) fn pin_for(&self, kind: &str) -> Option<&str> {
        let key = match kind {
            "INV" => Kind::Inv,
            "AND2" => Kind::And2,
            "XOR2" => Kind::Xor2,
            "NAND2" => Kind::Nand2,
            "DFF" => Kind::Dff,
            _ => return None,
        };
        self.0.get(&key).map(String::as_str)
    }
}

pub(crate) fn read_net_weights<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, u8>, D::Error> {
    unique(d)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    mapped_sha256: String,
    #[serde(default, deserialize_with = "unique")]
    resize: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "unique")]
    split: BTreeMap<String, usize>,
    #[serde(
        default,
        deserialize_with = "unique",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    split_driver: BTreeMap<String, String>,
}

fn validate(families: &Families, outputs: &Outputs) -> Result<()> {
    let mut all = BTreeSet::new();
    if families.0.is_empty() || families.0.keys().ne(outputs.0.keys()) {
        return Err(
            "Expected matching drive_cells and drive_outputs technology definitions".into(),
        );
    }
    for (kind, group) in &families.0 {
        let mut sizes = BTreeSet::new();
        if !elaborate::identifier(&outputs.0[kind])
            || group.0.is_empty()
            || group.0.iter().any(|(name, size)| {
                !elaborate::identifier(name)
                    || !all.insert(name)
                    || !sizes.insert(size)
                    || !(1..=1024).contains(size)
            })
        {
            return Err("Invalid or ambiguous drive family".into());
        }
    }
    Ok(())
}

fn clock_nets(s: &Value) -> BTreeSet<&str> {
    let mut nets = BTreeSet::new();
    if let Some(clock) = s["clock"].as_str() {
        nets.insert(clock);
    }
    for k in ["groups", "branches"] {
        for g in s["cts"][k].as_array().into_iter().flatten() {
            for net in ["input", "intermediate", "output"] {
                if let Some(n) = g[net].as_str() {
                    nets.insert(n);
                }
            }
        }
    }
    nets
}

// Master changes preserve clock polarity and depth only for the explicit CTS
// inverter pairs. Never use data-net splitting to change clock topology.
fn clock_driver(s: &Value, name: &str, net: &str) -> bool {
    let tree = &s["cts"];
    tree["clock_polarity_verified"] == true
        && ["groups", "branches"].iter().any(|k| {
            tree[*k].as_array().is_some_and(|groups| {
                groups.iter().any(|g| {
                    g["root"] == tree["root"]
                        && ((g["drivers"][0] == name && g["intermediate"] == net)
                            || (g["drivers"][1] == name && g["output"] == net))
                })
            })
        })
}

fn ratio(v: &Value) -> Result<f64> {
    let measured = v["value"].as_f64().ok_or("Missing measured value")?;
    let limit = v["limit"].as_f64().ok_or("Missing measured limit")?;
    if !(limit > 0. && measured > limit && (measured / limit).is_finite()) {
        return Err("Invalid electrical violation".into());
    }
    Ok(measured / limit)
}

/// Derive a candidate from a mapped synthesis record, the complete STA report
/// and the target technology. A proposed drive is a starting point only. The
/// caller must re-place, route and evaluate every corner before accepting it.
pub fn propose_electrical(synth: &Value, timing: &Value, tech: &Value) -> Result<Value> {
    let families: Families =
        serde_json::from_value(tech["drive_cells"].clone()).map_err(|_| "Missing drive_cells")?;
    let outputs: Outputs = serde_json::from_value(tech["drive_outputs"].clone())
        .map_err(|_| "Missing drive_outputs")?;
    validate(&families, &outputs)?;
    let pin = synth["mapped_sha256"]
        .as_str()
        .ok_or("Missing mapped SHA256")?;
    if synth["verification"]["status"] != "PASS"
        || synth["electrical_eco"].is_object()
        || timing["schema"] != "siliconforge.sta.v1"
        || timing["release_allowed"] != false
        || pin
            != digest(
                synth["mapped_verilog"]
                    .as_str()
                    .ok_or("Missing mapped Verilog")?
                    .as_bytes(),
            )
        || timing["mapped_sha256"] != pin
        || synth["top"] != timing["top"]
        || (!timing["binding"].is_null() && timing["binding"]["mapped_sha256"] != pin)
    {
        return Err("Expected STA bound to the original mapped implementation".into());
    }
    let mut plan = Plan {
        mapped_sha256: pin.into(),
        resize: BTreeMap::new(),
        split: BTreeMap::new(),
        split_driver: BTreeMap::new(),
    };
    let gates: Vec<Instance> = serde_json::from_value(synth["instances"].clone())
        .map_err(|_| "Missing mapped instances")?;
    let inputs: Vec<String> =
        serde_json::from_value(synth["inputs"].clone()).map_err(|_| "Missing inputs")?;
    let ports: Vec<String> =
        serde_json::from_value(synth["outputs"].clone()).map_err(|_| "Missing outputs")?;
    let wires: BTreeSet<String> =
        serde_json::from_value(synth["wires"].clone()).map_err(|_| "Invalid wires")?;
    let mapped = mapping::render(
        synth["top"].as_str().ok_or("Missing top")?,
        &inputs,
        &ports,
        &gates,
        &wires,
    );
    if synth["mapped_verilog"] != mapped || gates.len() > 65_536 {
        return Err("Instance pins do not match the mapped implementation".into());
    }
    let clocks = clock_nets(synth);
    let mut seen = BTreeSet::new();
    let mut nets = BTreeMap::new();
    let mut drivers = BTreeMap::new();
    let mut fanout = BTreeMap::<&str, usize>::new();
    for g in &gates {
        let output = outputs.0.get(&g.kind).ok_or("Unclassified drive kind")?;
        let driven = g.pins.get(output).ok_or("Unbound output pin")?;
        if !seen.insert(&g.name) || drivers.insert(driven.as_str(), g).is_some() {
            return Err("Duplicate gate or multiple drivers".into());
        }
        for (p, n) in &g.pins {
            nets.insert(format!("pin:{}/{p}", g.name), n.as_str());
            if p != output {
                *fanout.entry(n).or_default() += 1;
            }
        }
    }
    let mut stressed = BTreeMap::<String, f64>::new();
    let mut observe = |id: &str, v: &Value| -> Result<()> {
        let n = v["net"].as_str().ok_or("Missing stressed net")?;
        if nets.get(id).copied() != Some(n)
            && !(id.strip_prefix("port:") == Some(n) && inputs.iter().chain(&ports).any(|p| p == n))
        {
            return Err("Electrical marker is not on this pin".into());
        }
        let load = ratio(v)?;
        let old = stressed.entry(n.into()).or_insert(1.);
        *old = old.max(load);
        Ok(())
    };
    for (pins, count) in [
        ("overloaded_pins_ff", "max_cap_violations"),
        ("slow_pins_ps", "max_slew_violations"),
    ] {
        let rows = timing[pins]
            .as_object()
            .ok_or("Expected full electrical STA details")?;
        if timing[count] != rows.len() {
            return Err("Inconsistent STA marker count".into());
        }
        for (id, v) in rows {
            observe(id, v)?;
        }
    }
    let mut hits = 0_u64;
    for v in timing["clamp_details"]
        .as_array()
        .ok_or("Missing clamp details")?
    {
        let n = v["hits"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("Invalid clamp hits")?;
        hits = hits.checked_add(n).ok_or("Too many clamp hits")?;
        if v["side"] == "above" {
            observe(v["id"].as_str().ok_or("Missing pin")?, v)?;
        } else if v["side"] != "below" {
            return Err("Unknown clamp direction".into());
        }
    }
    let clamped = timing["clamped_lookups"]
        .as_u64()
        .ok_or("Missing clamp total")?;
    // One lookup can exceed both axes.
    if !(clamped..=clamped.saturating_mul(2)).contains(&hits) {
        return Err("Incomplete clamp evidence".into());
    }
    for (net, pressure) in stressed {
        let Some(g) = drivers.get(net.as_str()) else {
            continue;
        };
        let clock = clocks.contains(net.as_str());
        if clock && (g.kind != Kind::Inv || !clock_driver(synth, &g.name, &net)) {
            continue;
        }
        let family = &families.0[&g.kind].0;
        let size = *family.get(&g.master).ok_or("Unknown source drive")?;
        let strongest = *family.values().max().ok_or("Empty drive family")?;
        let required = (size as f64 * pressure * 1.1).ceil().min(strongest as f64);
        if size < strongest {
            let (choice, _) = family
                .iter()
                .filter(|(_, n)| **n as f64 >= required)
                .min_by_key(|(_, n)| **n)
                .ok_or("Missing stronger equivalent")?;
            plan.resize.insert(g.name.clone(), choice.clone());
        }
        let loads = fanout.get(net.as_str()).copied().unwrap_or_default();
        if !clock
            && loads >= 2
            && wires.contains(&net)
            && pressure * size as f64 > strongest as f64
            && synth["cts"]["signal_groups"].is_array()
        {
            plan.split.insert(net, loads.div_ceil(2).min(64));
        }
    }
    serde_json::to_value(plan).map_err(|e| e.to_string())
}

pub(crate) fn apply(
    s: &mut Value,
    config: &[u8],
    families: &Families,
    outputs: &Outputs,
    plan: &Plan,
) -> Result<()> {
    let mapping: Map = json_input(config)?;
    mapping.validate()?;
    validate(families, outputs)?;
    if s["mapped_sha256"] != plan.mapped_sha256
        || s.get("electrical_eco").is_some()
        || (plan.resize.is_empty() && plan.split.is_empty())
    {
        return Err("Stale or empty electrical plan".into());
    }
    for (net, master) in &plan.split_driver {
        let inv = mapping.cells.get(&Kind::Inv).ok_or("Expected inverter")?;
        let sizes = &families
            .0
            .get(&Kind::Inv)
            .ok_or("Missing inverter family")?
            .0;
        if !plan.split.contains_key(net)
            || sizes
                .get(master)
                .zip(sizes.get(&inv.master))
                .is_none_or(|(to, from)| to < from)
        {
            return Err("Expected an equivalent first-stage drive on a split net".into());
        }
    }
    for (&kind, cell) in &mapping.cells {
        let pin = if kind == Kind::Dff { "Q" } else { "Y" };
        if outputs.0.get(&kind) != cell.pins.get(pin)
            || !families
                .0
                .get(&kind)
                .is_some_and(|f| f.0.contains_key(&cell.master))
        {
            return Err("Drive technology disagrees with the mapping".into());
        }
    }
    let mut gates: Vec<Instance> =
        serde_json::from_value(s["instances"].clone()).map_err(|e| e.to_string())?;
    let mut wires: BTreeSet<String> =
        serde_json::from_value(s["wires"].clone()).map_err(|e| e.to_string())?;
    let inputs: Vec<String> =
        serde_json::from_value(s["inputs"].clone()).map_err(|e| e.to_string())?;
    let ports: Vec<String> =
        serde_json::from_value(s["outputs"].clone()).map_err(|e| e.to_string())?;
    let clocks = clock_nets(s);
    let mut old = BTreeMap::new();
    for g in &mut gates {
        if let Some(master) = plan.resize.get(&g.name) {
            let sizes = &families.0[&g.kind].0;
            let net = &g.pins[&outputs.0[&g.kind]];
            if (clocks.contains(net.as_str())
                && (g.kind != Kind::Inv || !clock_driver(s, &g.name, net)))
                || sizes
                    .get(&g.master)
                    .zip(sizes.get(master))
                    .is_none_or(|(from, to)| from >= to)
            {
                return Err(format!("Not a stronger equivalent for {}", g.name));
            }
            old.insert(
                g.name.clone(),
                std::mem::replace(&mut g.master, master.clone()),
            );
        }
    }
    if old.len() != plan.resize.len() {
        return Err("Unknown sizing instance".into());
    }
    let mut cts = s["cts"].clone();
    let buffers = if !plan.split.is_empty() {
        add_pairs(
            &mapping,
            &mut gates,
            &mut wires,
            inputs.iter().chain(&ports),
            &mut cts,
            plan,
            &clocks,
        )?
    } else {
        0
    };
    // Undo only the declared operations and require exact reconstruction of
    // the original mapped Verilog. No pin swaps or state changes are allowed.
    let (pairs, logic) = gates.split_at(buffers);
    let mut reverse = BTreeMap::new();
    let mut original_wires = wires.clone();
    for pair in pairs.chunks_exact(2) {
        let inv = &mapping.cells[&Kind::Inv].pins;
        let source = &pair[0].pins[&inv["A"]];
        let mid = &pair[0].pins[&inv["Y"]];
        let out = &pair[1].pins[&inv["Y"]];
        if !pair.iter().all(|g| g.kind == Kind::Inv)
            || pair[1].pins[&inv["A"]] != *mid
            || !original_wires.remove(mid)
            || !original_wires.remove(out)
            || !plan.split.contains_key(source)
            || reverse.insert(out, source).is_some()
        {
            return Err("Broken electrical inverter pair".into());
        }
    }
    let mut original = logic.to_vec();
    for g in &mut original {
        if let Some(master) = old.get(&g.name) {
            g.master.clone_from(master);
        }
        for net in g.pins.values_mut() {
            if let Some(source) = reverse.get(net) {
                net.clone_from(source);
            }
        }
    }
    let previous = mapping::render(
        s["top"].as_str().ok_or("Missing top")?,
        &inputs,
        &ports,
        &original,
        &original_wires,
    );
    if digest(previous.as_bytes()) != plan.mapped_sha256 {
        return Err("Electrical rewrite did not preserve mapped connectivity".into());
    }
    let mapped = mapping::render(
        s["top"].as_str().ok_or("Missing top")?,
        &inputs,
        &ports,
        &gates,
        &wires,
    );
    if buffers > 0 {
        s["counts"]["INV"] = json!(s["counts"]["INV"].as_u64().unwrap_or(0) + buffers as u64);
        s["cts"] = cts;
    }
    s["electrical_eco"] = json!({"schema":"siliconforge.electrical-eco.v1","input_mapped_sha256":plan.mapped_sha256,
        "original_masters":old,"resize":plan.resize,"split":plan.split,"inverters":buffers,
        "data_polarity_verified":true,"release_allowed":false});
    if !plan.split_driver.is_empty() {
        s["electrical_eco"]["split_driver"] = json!(plan.split_driver);
    }
    s["instances"] = json!(gates);
    s["wires"] = json!(wires);
    s["mapped_sha256"] = json!(digest(mapped.as_bytes()));
    s["mapped_verilog"] = json!(mapped);
    Ok(())
}

fn add_pairs<'a>(
    mapping: &Map,
    gates: &mut Vec<Instance>,
    wires: &mut BTreeSet<String>,
    ports: impl Iterator<Item = &'a String>,
    cts: &mut Value,
    plan: &Plan,
    clocks: &BTreeSet<&str>,
) -> Result<usize> {
    let inv = mapping.cells.get(&Kind::Inv).ok_or("No inverter")?;
    let old_count = cts["signal_inverters"]
        .as_u64()
        .ok_or("Expected buffered CTS")?;
    let repeater = cts["repeater_master"]
        .as_str()
        .unwrap_or(&inv.master)
        .to_owned();
    let groups = cts["signal_groups"]
        .as_array_mut()
        .ok_or("Expected signal buffer groups")?;
    let names = ports
        .cloned()
        .chain(wires.iter().cloned())
        .chain(gates.iter().map(|g| g.name.clone()))
        .collect();
    let mut builder = mapping::Builder {
        cells: mapping,
        names,
        bit: None,
        instances: vec![],
    };
    let mut loads = BTreeMap::<String, Vec<(usize, String)>>::new();
    for (i, g) in gates.iter().enumerate() {
        for logical in ["A", "B", "D"] {
            if let Some(pin) = mapping.cells[&g.kind].pins.get(logical) {
                let net = &g.pins[pin];
                if plan.split.contains_key(net) {
                    loads.entry(net.clone()).or_default().push((i, pin.clone()));
                }
            }
        }
    }
    for (net, &limit) in &plan.split {
        if !wires.contains(net)
            || clocks.contains(net.as_str())
            || !(1..=64).contains(&limit)
            || groups.iter().any(|g| g["intermediate"] == *net)
        {
            return Err("Expected an internal data net and fanout 1..64".into());
        }
        let pins = loads
            .get(net)
            .ok_or("Requested net has no data receivers")?;
        let branches = pins.len().div_ceil(limit);
        if branches < 2 || builder.instances.len() + gates.len() + 2 * branches > 65_536 {
            return Err("Expected a bounded fanout reduction".into());
        }
        let mut targets = vec![];
        for i in 0..branches {
            let id = builder.instances.len() / 2;
            let mid = builder.invert(&format!("buf_eco_{id}_n"), net);
            let out = builder.invert(&format!("buf_eco_{id}_p"), &mid);
            let n = builder.instances.len();
            if let Some(driver) = plan.split_driver.get(net) {
                builder.instances[n - 2].master.clone_from(driver);
            }
            builder.instances[n - 1].master.clone_from(&repeater);
            wires.insert(mid.clone());
            wires.insert(out.clone());
            let a = &builder.instances[n - 2].name;
            let b = &builder.instances[n - 1].name;
            targets.push(a.clone());
            let mut sinks = vec![];
            for (index, pin) in &pins[i * pins.len() / branches..(i + 1) * pins.len() / branches] {
                let g = &mut gates[*index];
                let value = g.pins.get_mut(pin).ok_or("Missing ECO sink")?;
                if *value != *net {
                    return Err("Stale ECO sink".into());
                }
                value.clone_from(&out);
                sinks.push(g.name.clone());
                for group in groups.iter_mut().filter(|v| v["drivers"][0] == g.name) {
                    group["input"] = json!(out);
                }
            }
            groups.push(
                json!({"root":net,"input":net,"intermediate":mid,"output":out,
                "drivers":[a,b],"sinks":sinks,"eco":true}),
            );
        }
        for group in groups.iter_mut().filter(|v| v["output"] == *net) {
            group["sinks"] = json!(targets);
        }
    }
    let count = builder.instances.len();
    cts["signal_inverters"] = json!(old_count + count as u64);
    builder.instances.append(gates);
    *gates = builder.instances;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAP: &[u8] = include_bytes!("../../../../examples/counter/map.json");

    #[test]
    fn clock_sizing_checks_pair_identity_and_preserves_all_sinks() {
        let mut design = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            MAP,
        )
        .unwrap();
        cts::insert_buffered(
            &mut design,
            MAP,
            4,
            &BTreeMap::new(),
            2,
            Some("INV_X2"),
            (false, &[]),
        )
        .unwrap();
        let tech = json!({"drive_cells":{"INV":{"INV_X1":1,"INV_X2":2,"INV_X4":4},"AND2":{"AND2_X1":1},
            "DFF":{"DFF_X1":1},"XOR2":{"XOR2_X1":1}},
            "drive_outputs":{"INV":"Y","XOR2":"Y","AND2":"Y","DFF":"Q"}});
        let families = serde_json::from_value(tech["drive_cells"].clone()).unwrap();
        let outputs = serde_json::from_value(tech["drive_outputs"].clone()).unwrap();
        let tree = design["cts"].clone();
        let leaf = &tree["groups"][0];
        let name = leaf["drivers"][1].as_str().unwrap();
        let id = format!("pin:{name}/Y");
        let timing = json!({"schema":"siliconforge.sta.v1","top":design["top"],"mapped_sha256":design["mapped_sha256"],
            "release_allowed":false,"overloaded_pins_ff":{},"max_cap_violations":0,
            "slow_pins_ps":{id:{"net":leaf["output"],"limit":1.0,"value":3.0}},"max_slew_violations":1,
            "clamp_details":[],"clamped_lookups":0});
        let proposed = propose_electrical(&design, &timing, &tech).unwrap();
        assert_eq!(proposed["resize"][name], "INV_X4");
        assert_eq!(proposed["split"], json!({}));
        let plan: Plan = serde_json::from_value(proposed).unwrap();
        let mut corrupt = design.clone();
        corrupt["cts"]["groups"][0]["drivers"][1] = json!("wrong");
        assert!(apply(&mut corrupt, MAP, &families, &outputs, &plan).is_err());
        apply(&mut design, MAP, &families, &outputs, &plan).unwrap();
        assert_eq!(design["cts"], tree);
        assert_ne!(design["mapped_sha256"], plan.mapped_sha256);
        assert_eq!(design["electrical_eco"]["original_masters"][name], "INV_X2");
    }

    #[test]
    fn measured_overload_is_resized_and_split_without_clock_or_logic_change() {
        let mut design = compile(
            include_bytes!("../../../../examples/counter/counter.v"),
            MAP,
        )
        .unwrap();
        cts::insert_buffered(
            &mut design,
            MAP,
            4,
            &BTreeMap::new(),
            2,
            Some("INV_X2"),
            (false, &[]),
        )
        .unwrap();
        let tech = json!({"drive_cells":{"INV":{"INV_X1":1,"INV_X2":2},"AND2":{"AND2_X1":1,"AND2_X2":2},
            "DFF":{"DFF_X1":1,"DFF_X2":2},"XOR2":{"XOR2_X1":1,"XOR2_X2":2}},
            "drive_outputs":{"INV":"Y","XOR2":"Y","AND2":"Y","DFF":"Q"}});
        let families = serde_json::from_value(tech["drive_cells"].clone()).unwrap();
        let outputs = serde_json::from_value(tech["drive_outputs"].clone()).unwrap();
        let gates = design["instances"].as_array().unwrap();
        let (gate, pin, net) = gates
            .iter()
            .find_map(|g| {
                let p = if g["kind"] == "DFF" { "Q" } else { "Y" };
                let n = &g["pins"][p];
                let loads = gates
                    .iter()
                    .flat_map(|v| v["pins"].as_object().unwrap().values())
                    .filter(|v| *v == n)
                    .count();
                (loads >= 3
                    && g["master"].as_str()?.ends_with("_X1")
                    && !clock_nets(&design).contains(n.as_str()?)
                    && design["wires"].as_array()?.contains(n))
                .then_some((g, p, n))
            })
            .unwrap();
        let name = gate["name"].as_str().unwrap().to_owned();
        let id = format!("pin:{name}/{pin}");
        let mut timing = json!({"schema":"siliconforge.sta.v1","top":design["top"],"mapped_sha256":design["mapped_sha256"],
            "release_allowed":false,"overloaded_pins_ff":{id.clone():{"net":net,"limit":1.0,"value":4.0}},
            "slow_pins_ps":{},"max_cap_violations":1,"max_slew_violations":0,"clamp_details":[],"clamped_lookups":0});
        let proposed = propose_electrical(&design, &timing, &tech).unwrap();
        let mut plan: Plan = serde_json::from_value(proposed).unwrap();
        assert_eq!(plan.resize.len(), 1);
        assert_eq!(plan.split.len(), 1);
        let mut changed = design.clone();
        changed["instances"][0]["master"] = json!("unrelated");
        assert!(propose_electrical(&changed, &timing, &tech).is_err());
        let mut altered = timing.clone();
        altered["overloaded_pins_ff"][&id]["limit"] = json!(0.);
        assert!(propose_electrical(&design, &altered, &tech).is_err());
        let mut clock = timing.clone();
        let key = "port:clk";
        clock["overloaded_pins_ff"] = json!({key:{"net":"clk","limit":1.,"value":5.}});
        let skip = propose_electrical(&design, &clock, &tech).unwrap();
        assert_eq!(skip["resize"], json!({}));
        assert_eq!(skip["split"], json!({}));
        timing["overloaded_pins_ff"][&id]["net"] = json!("unrelated");
        assert!(propose_electrical(&design, &timing, &tech).is_err());
        let previous = design.clone();
        plan.split.insert("clk".into(), 1);
        assert!(apply(&mut design, MAP, &families, &outputs, &plan).is_err());
        plan.split.remove("clk");
        assert_eq!(design, previous);
        let intended = plan.resize.insert(name.clone(), "UNBOUND".into()).unwrap();
        assert!(apply(&mut design, MAP, &families, &outputs, &plan).is_err());
        assert_eq!(design, previous);
        plan.resize.insert(name, intended);
        let key = plan.split.keys().next().unwrap().clone();
        plan.split_driver
            .insert("unrelated".to_owned(), "INV_X2".to_owned());
        assert!(apply(&mut design, MAP, &families, &outputs, &plan).is_err());
        plan.split_driver.clear();
        plan.split_driver.insert(key.clone(), "AND2_X2".into());
        assert!(apply(&mut design, MAP, &families, &outputs, &plan).is_err());
        assert_eq!(design, previous);
        plan.split_driver.insert(key.clone(), "INV_X2".into());
        apply(&mut design, MAP, &families, &outputs, &plan).unwrap();
        assert_eq!(design["electrical_eco"]["data_polarity_verified"], true);
        assert_eq!(design["electrical_eco"]["inverters"], 4);
        assert_eq!(design["electrical_eco"]["split_driver"][&key], "INV_X2");
        for idx in [0, 2] {
            assert_eq!(design["instances"][idx]["master"], "INV_X2");
        }
        assert_eq!(design["cts"]["groups"], previous["cts"]["groups"]);
        assert_ne!(design["mapped_sha256"], previous["mapped_sha256"]);
        assert!(apply(&mut design, MAP, &families, &outputs, &plan).is_err());
    }
}
