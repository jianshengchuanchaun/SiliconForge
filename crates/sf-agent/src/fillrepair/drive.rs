//! Fold a measured post-fill sizing delta into the original, single-pass ECO.
//! The mapped graph used to identify failing pins includes prior ECO pairs.
//! The graph on which the physical backend replays the plan does not.
use super::*;

fn applied<'a>(plan: &Value, synth: &'a Value) -> Result<BTreeSet<&'a str>> {
    let receipt = &synth["electrical_eco"];
    let empty = json!({});
    let resize = plan.get("resize").unwrap_or(&empty);
    let split = plan.get("split").unwrap_or(&empty);
    if receipt["schema"] != "siliconforge.electrical-eco.v1"
        || receipt["release_allowed"] != false
        || receipt["data_polarity_verified"] != true
        || !plan["mapped_sha256"]
            .as_str()
            .is_some_and(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
        || receipt["input_mapped_sha256"] != plan["mapped_sha256"]
        || receipt["input_mapped_sha256"] == synth["mapped_sha256"]
        || receipt["resize"] != *resize
        || receipt["split"] != *split
        || receipt.get("split_driver").unwrap_or(&empty)
            != plan.get("split_driver").unwrap_or(&empty)
    {
        return Err("Stale electrical ECO receipt".into());
    }
    let changes = resize.as_object().ok_or("Invalid sizing plan")?;
    let roots = split.as_object().ok_or("Invalid split plan")?;
    let old = receipt["original_masters"]
        .as_object()
        .ok_or("Missing original masters")?;
    let mut first = BTreeMap::new();
    let mut pairs = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for group in synth["cts"]["signal_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["eco"] == true)
    {
        let root = group["root"].as_str().ok_or("Missing ECO root")?;
        seen.insert(root);
        for i in 0..2 {
            let name = group["drivers"][i].as_str().ok_or("Missing ECO inverter")?;
            if i == 0
                && let Some(master) = plan["split_driver"].get(root)
            {
                first.insert(name, master);
            }
            if !pairs.insert(name) || changes.contains_key(name) {
                return Err("Invalid split driver".into());
            }
        }
    }
    if seen.iter().copied().ne(roots.keys().map(String::as_str))
        || receipt["inverters"] != pairs.len()
        || old.len() != changes.len()
    {
        return Err("Inconsistent ECO counts".into());
    }
    let mut matched = 0;
    let gates = synth["instances"].as_array().ok_or("Missing ECO gates")?;
    for (i, gate) in gates.iter().enumerate() {
        let name = gate["name"].as_str().ok_or("Missing gate name")?;
        if first
            .get(name)
            .is_some_and(|master| gate["master"] != **master)
        {
            return Err("Inconsistent split drive".into());
        }
        if pairs.contains(name) != (i < pairs.len()) {
            return Err("Inconsistent ECO gate set".into());
        }
        if let Some(master) = changes.get(name) {
            if gate["master"] != *master
                || !old.get(name).is_some_and(|v| v.is_string() && v != master)
            {
                return Err("Wrong applied ECO master".into());
            }
            matched += 1;
        }
    }
    if matched != changes.len() || pairs.len() > gates.len() {
        return Err("Missing ECO instance".into());
    }
    Ok(pairs)
}

pub(super) fn check_replay(before: &Value, after: &Value, plan: &Value, pin: &Value) -> Result<()> {
    applied(plan, after)?;
    let old = before["instances"]
        .as_array()
        .ok_or("Missing original gates")?;
    let new = after["instances"]
        .as_array()
        .ok_or("Missing replayed gates")?;
    let previous = &before["electrical_eco"];
    if after["mapped_sha256"] != *pin
        || plan["mapped_sha256"] != previous["input_mapped_sha256"]
        || after["electrical_eco"]["split"] != previous["split"]
        || after["electrical_eco"]["split_driver"] != previous["split_driver"]
        || before["cts"] != after["cts"]
        || old.len() != new.len()
        || !old.iter().zip(new).all(|(a, b)| {
            let Some(name) = a["name"].as_str() else {
                return false;
            };
            a["name"] == b["name"]
                && a["pins"] == b["pins"]
                && a["kind"] == b["kind"]
                && plan["resize"].get(name).unwrap_or(&a["master"]) == &b["master"]
        })
    {
        return Err("Drive replay changed topology or violated the original ECO binding".into());
    }
    Ok(())
}

pub(super) fn recipes(p: &Value, s: &Value, t: &Value, tech: &Value) -> Result<Vec<Value>> {
    let original = &p["electrical_eco"];
    let inserted = applied(original, s)?;
    // Treat the current mapped Verilog as the analysis baseline only. Keep its
    // actual hash, pin bindings and all measured STA records intact. The delta
    // itself must never be submitted as a second, stacked implementation plan.
    let mut current = s.clone();
    current
        .as_object_mut()
        .ok_or("Missing synthesis")?
        .remove("electrical_eco");
    let delta = sf_physical::synthesis::propose_electrical(&current, t, tech)?;
    let proposals = delta["resize"]
        .as_object()
        .ok_or("Missing drive proposal")?;
    let mut weights: BTreeMap<String, u8> = match tech.get("net_weights") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| "Invalid net weights")?,
        None => BTreeMap::new(),
    };
    let mut selected = BTreeSet::new();
    // Only pull data branches with multiple receivers. In particular, a CTS
    // pair can be sized by the proposer but never receives a data-net bias.
    if tech["timing_sweeps"].as_u64().is_some_and(|n| n > 0) {
        for group in s["cts"]["signal_groups"].as_array().into_iter().flatten() {
            let driver = group["drivers"][1]
                .as_str()
                .ok_or("Missing signal driver")?;
            if proposals.contains_key(driver)
                && !inserted.contains(driver)
                && group["sinks"].as_array().is_some_and(|g| g.len() >= 2)
            {
                selected.insert(group["output"].as_str().ok_or("Missing signal output")?);
            }
        }
    }
    let mut full = original.clone();
    let mut light = original.clone();
    let mut count = 0;
    for gate in current["instances"]
        .as_array()
        .ok_or("Missing mapped gates")?
    {
        let name = gate["name"].as_str().ok_or("Missing instance name")?;
        let Some(next) = proposals.get(name) else {
            continue;
        };
        if inserted.contains(name) {
            continue;
        }
        let kind = gate["kind"].as_str().ok_or("Missing logic kind")?;
        let family = tech["drive_cells"][kind]
            .as_object()
            .ok_or("Missing drive family")?;
        let strength = |v: &Value| {
            v.as_str()
                .and_then(|key| family.get(key))
                .and_then(Value::as_u64)
                .ok_or("Unknown drive")
        };
        // Larger driver inputs increase the load on their own predecessors.
        // Compare the measured minimum to a second plan with 2x headroom.
        let twice = 2 * strength(&gate["master"])?;
        let target = twice.max(strength(next)?);
        let (stronger, _) = family
            .iter()
            .min_by_key(|(_, n)| {
                let v = n.as_u64().unwrap_or_default();
                (v < target, v.abs_diff(target))
            })
            .ok_or("Empty drive family")?;
        full["resize"][name] = json!(stronger);
        light["resize"][name] = next.clone();
        count += 1;
        if count == MAX_TARGETS {
            break;
        }
    }
    if count == 0 {
        return Ok(vec![]);
    }
    let mut changed = false;
    for wire in selected.into_iter().take(MAX_TARGETS) {
        if weights.len() == 4096 && !weights.contains_key(wire) {
            continue;
        }
        let bias = weights.entry(wire.to_owned()).or_insert(1);
        if *bias < 32 {
            *bias += 1;
            changed = true;
        }
    }
    let mut plans = Vec::new();
    for plan in [full, light] {
        let plain = json!({"preserve_tree":true,"electrical_eco":plan});
        if plans.contains(&plain) {
            continue;
        }
        if changed {
            let mut weighted = plain.clone();
            weighted["net_weights"] = json!(weights);
            plans.push(weighted);
        }
        plans.push(plain);
    }
    Ok(plans)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A resized source drives two ECO branches. Both their positive and
    // negative inverters are absent in the original implementation.
    fn fixture(drive: &str) -> (Value, Value, Value, Value) {
        let original = digest(b"pre-ECO implementation");
        let resize = json!({"pre":"X2","source":drive});
        let p = json!({"electrical_eco":{"mapped_sha256":original,
            "resize":resize,"split":{"branch":1}}});
        let mut text = String::from("module top(input wire a, output wire z, w);\n");
        let wires = ["b0", "b1", "branch", "m0", "m1", "mid"];
        for wire in wires {
            text.push_str(&format!("  wire {wire};\n"));
        }
        let mut instances = Vec::new();
        for (name, master, i, o) in [
            ("neg0", "X1", "branch", "m0"),
            ("pos0", "X2", "m0", "b0"),
            ("neg1", "X1", "branch", "m1"),
            ("pos1", "X2", "m1", "b1"),
            ("pre", "X2", "a", "mid"),
            ("source", drive, "mid", "branch"),
            ("sink0", "X1", "b0", "z"),
            ("sink1", "X1", "b1", "w"),
        ] {
            text.push_str(&format!("  {master} {name} (.A({i}), .Y({o}));\n"));
            instances.push(json!({"name":name,"kind":"INV","master":master,"pins":{"A":i,"Y":o}}));
        }
        text.push_str("endmodule\n");
        let pin = digest(text.as_bytes());
        let s = json!({"top":"top","verification":{"status":"PASS"},
            "mapped_sha256":pin,"mapped_verilog":text,"instances":instances,
            "inputs":["a"],"outputs":["z","w"],"wires":wires,
            "cts":{"signal_groups":[
                {"root":"a","drivers":["pre","source"],"output":"branch","sinks":["neg0","neg1"]},
                {"root":"branch","drivers":["neg0","pos0"],"output":"b0","sinks":["sink0"],"eco":true},
                {"root":"branch","drivers":["neg1","pos1"],"output":"b1","sinks":["sink1"],"eco":true}]},
            "electrical_eco":{"schema":"siliconforge.electrical-eco.v1",
                "input_mapped_sha256":original,"resize":resize,"split":{"branch":1},
                "original_masters":{"pre":"X1","source":"X1"},"inverters":4,
                "data_polarity_verified":true,"release_allowed":false}});
        let t = json!({"schema":"siliconforge.sta.v1","top":"top","release_allowed":false,
            "mapped_sha256":pin, "binding":{"mapped_sha256":pin},
            "slow_pins_ps":{"pin:neg0/A":{"net":"branch","value":11,"limit":10},
                            "pin:neg1/A":{"net":"branch","value":12,"limit":10}},
            "overloaded_pins_ff":{"pin:neg0/Y":{"net":"m0","value":12,"limit":10}},
            "max_cap_violations":1,"max_slew_violations":2,"clamp_details":[],"clamped_lookups":0});
        let tech = json!({"drive_cells":{"INV":{"X1":1,"X2":2,"X3":3,"X4":4,"X8":8}},
            "drive_outputs":{"INV":"Y"},"timing_sweeps":5,"net_weights":{"mid":2,"branch":3}});
        (p, s, t, tech)
    }

    #[test]
    fn repeated_sizing_keeps_single_original_plan_and_ignores_split_inverters() {
        for (current, up) in [("X2", "X4"), ("X4", "X8")] {
            let (p, s, t, tech) = fixture(current);
            let plans = recipes(&p, &s, &t, &tech).unwrap();
            let expected = json!({"mapped_sha256":p["electrical_eco"]["mapped_sha256"],
                "resize":{"pre":"X2","source":up},"split":{"branch":1}});
            assert_eq!(plans[0]["electrical_eco"], expected);
            assert_eq!(plans[0]["net_weights"], json!({"mid":2,"branch":4}));
            assert_eq!(plans[1]["electrical_eco"], expected);
            assert!(plans[1].get("net_weights").is_none());
            assert!(
                plans
                    .iter()
                    .all(|v| v["preserve_tree"] == true && v.get("repeat_nets").is_none())
            );
            assert_eq!(plans, recipes(&p, &s, &t, &tech).unwrap());
        }
        let (p, s, t, tech) = fixture("X8");
        assert!(recipes(&p, &s, &t, &tech).unwrap().is_empty());
    }

    #[test]
    fn replay_rejects_a_changed_tree_or_pin_even_with_matching_sizing_receipt() {
        let (_, before, _, _) = fixture("X2");
        let (project, mut after, _, _) = fixture("X4");
        let plan = &project["electrical_eco"];
        let pin = after["mapped_sha256"].clone();
        check_replay(&before, &after, plan, &pin).unwrap();
        after["cts"]["signal_groups"][0]["sinks"] = json!(["neg0"]);
        assert!(check_replay(&before, &after, plan, &pin).is_err());
        after["cts"] = before["cts"].clone();
        after["instances"][0]["pins"]["A"] = json!("m1");
        assert!(check_replay(&before, &after, plan, &pin).is_err());
    }

    #[test]
    fn stale_receipt_pin_or_implementation_is_rejected() {
        let (p, s, t, tech) = fixture("X2");
        for key in [
            "input_mapped_sha256",
            "split",
            "resize",
            "original_masters",
            "inverters",
        ] {
            let mut stale = s.clone();
            stale["electrical_eco"][key] = Value::Null;
            assert!(recipes(&p, &stale, &t, &tech).is_err());
        }
        let mut wrong = t.clone();
        wrong["slow_pins_ps"]["pin:neg0/A"]["net"] = json!("m0");
        assert!(recipes(&p, &s, &wrong, &tech).is_err());
        wrong = t.clone();
        wrong["mapped_sha256"] = p["electrical_eco"]["mapped_sha256"].clone();
        assert!(recipes(&p, &s, &wrong, &tech).is_err());
    }
}
