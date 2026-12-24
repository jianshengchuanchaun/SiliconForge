//! Measured timing feedback. Derive edits only from the sealed STA report.
//! A probe does not update the source database or request process checks.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn eligible(s: &Value, p: &Value) -> Result<BTreeSet<String>> {
    let tree = &s["cts"];
    let inserted = tree["buffers"].as_u64().ok_or("CTS is required")?
        + tree["signal_inverters"]
            .as_u64()
            .ok_or("Signal buffering is required")?
        + tree["hold_inverters"].as_u64().unwrap_or_default();
    let mut eligible: BTreeSet<String> =
        serde_json::from_value(s["wires"].clone()).map_err(|_| "Missing wires")?;
    let pins = &p["cells"]["INV"]["pins"];
    let output = pins["Y"].as_str().ok_or("Missing inverter output")?;
    let gates = s["instances"].as_array().ok_or("Expected gates")?;
    for g in gates
        .get(..inserted as usize)
        .ok_or("Invalid CTS insertions")?
    {
        if g["kind"] != "INV"
            || !eligible.remove(g["pins"][output].as_str().ok_or("Unbound inverter")?)
        {
            return Err("Inconsistent inserted buffer set".into());
        }
    }
    // An existing tree already drives these sinks. Do not propose a duplicate
    // root pair or accidentally target a generated wire as an RTL net.
    for group in tree["signal_groups"]
        .as_array()
        .ok_or("Missing signal groups")?
    {
        eligible.remove(group["root"].as_str().ok_or("Unbound signal group")?);
    }
    Ok(eligible)
}

pub(super) fn rank(s: &Value, p: &Value, t: &Value) -> Result<Vec<(String, f64)>> {
    let eligible = eligible(s, p)?;
    let mut scores: BTreeMap<String, f64> = BTreeMap::new();
    for kind in ["slow_pins_ps", "overloaded_pins_ff"] {
        for hit in t[kind]
            .as_object()
            .ok_or("Missing electrical details")?
            .values()
        {
            let net = hit["net"].as_str().ok_or("No net for timing violation")?;
            if !eligible.contains(net) {
                continue;
            }
            let val = hit["value"].as_f64().ok_or("Missing measurement")?;
            let lim = hit["limit"].as_f64().ok_or("Missing limit")?;
            if lim <= 0. || val <= lim || !(val / lim).is_finite() {
                return Err("Invalid electrical limit".into());
            }
            let score = scores.entry(net.into()).or_default();
            *score = score.max(val / lim);
        }
    }
    let mut rows: Vec<_> = scores.into_iter().collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(rows)
}

/// Rank data ports and register-to-register sinks by measured hold deficit.
/// A single pair delays all loads, so screening uses every timing corner.
fn hold_inputs(
    s: &Value,
    t: &Value,
    existing: &BTreeMap<String, usize>,
    data_pin: &str,
) -> Result<Vec<(String, f64)>> {
    let inputs: BTreeSet<String> =
        serde_json::from_value(s["inputs"].clone()).map_err(|_| "Expected input ports")?;
    let clk = s["clock"].as_str().ok_or("Missing clock")?;
    let endpoints: BTreeSet<String> = s["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["kind"] == "DFF")
        .filter_map(|g| Some(format!("pin:{}/{}", g["name"].as_str()?, data_pin)))
        .collect();
    let mut deficits = BTreeMap::<String, f64>::new();
    for c in t["corners"].as_array().ok_or("Missing corners")? {
        if c["clock"] != clk {
            return Err("Hold clock mismatch".into());
        }
        for v in c["hold"]["violating_endpoints"]
            .as_array()
            .ok_or("Missing hold paths")?
        {
            let source = v["startpoint"].as_str().unwrap_or_default();
            let target = if let Some(port) = source.strip_prefix("port:") {
                if port == clk || s["reset"] == port || !inputs.contains(port) {
                    continue;
                }
                port
            } else if source.starts_with("pin:") {
                let endpoint = v["id"].as_str().unwrap_or_default();
                if !endpoints.contains(endpoint) {
                    continue;
                }
                endpoint
            } else {
                continue;
            };
            if existing.get(target).is_some_and(|n| *n >= 16) {
                continue;
            }
            let slack = v["slack_ns"].as_f64().ok_or("Invalid hold slack")?;
            if slack < 0.0 {
                let worst = deficits.entry(target.to_owned()).or_default();
                *worst = worst.max(-slack);
            }
        }
    }
    let mut rows: Vec<_> = deficits.into_iter().collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(rows)
}

const LIMITS: [&str; 3] = [
    "max_slew_violations",
    "max_cap_violations",
    "clamped_lookups",
];
fn safe_corner(before: &Value, after: &Value) -> bool {
    LIMITS.iter().all(|k| matches!((before[*k].as_u64(), after[*k].as_u64()), (Some(x),Some(y)) if y<=x))
    && ["setup","hold"].iter().all(|k| {
        let (a,z)=(&before[*k],&after[*k]);
        matches!((a["violations"].as_u64(),z["violations"].as_u64()),(Some(x),Some(y)) if y<=x)
        && matches!((a["wns_ns"].as_f64(),z["wns_ns"].as_f64()), (Some(x),Some(y)) if y>=x.min(0.0))
        && matches!((a["tns_ns"].as_f64(),z["tns_ns"].as_f64()),(Some(x),Some(y)) if y>=x.min(0.0))
        && a["endpoints"].is_u64() && a["endpoints"]==z["endpoints"]
    })
}
pub(super) fn safe_timing(before: &Value, after: &Value) -> bool {
    let (Some(old), Some(new)) = (before["corners"].as_array(), after["corners"].as_array()) else {
        return false;
    };
    !old.is_empty()
        && old.len() == new.len()
        && old.iter().zip(new).all(|(a, b)| {
            a["corner"].is_string() && a["corner"] == b["corner"] && safe_corner(a, b)
        })
        && safe_corner(before, after)
}
fn safe_hold(before: &Value, after: &Value) -> bool {
    safe_timing(before, after)
        && (after["hold"]["wns_ns"].as_f64() > before["hold"]["wns_ns"].as_f64()
            || after["hold"]["violations"].as_u64() < before["hold"]["violations"].as_u64())
}

// A hold edit can reorder chains. Recover the actual inserted instance names
// by chain target and stage, including names disambiguated during synthesis.
fn hold_stages(s: &Value) -> Result<BTreeMap<(String, usize), String>> {
    let tree = &s["cts"];
    let mut cursor = tree["buffers"].as_u64().ok_or("Missing clock drivers")? as usize;
    cursor = cursor
        .checked_add(s["electrical_eco"]["inverters"].as_u64().unwrap_or(0) as usize)
        .ok_or("Invalid pair count")?;
    let first = cursor;
    let gates = s["instances"].as_array().ok_or("Missing instances")?;
    let mut stages = BTreeMap::new();
    for chain in tree["hold_chains"]
        .as_array()
        .ok_or("Missing hold chains")?
    {
        let target = chain
            .get("endpoint")
            .unwrap_or(&chain["input"])
            .as_str()
            .ok_or("Missing hold target")?;
        let n = chain["pairs"]
            .as_u64()
            .filter(|n| (1..=16).contains(n))
            .ok_or("Unexpected hold depth")? as usize;
        for i in 0..2 * n {
            let g = gates.get(cursor).ok_or("Missing hold stage")?;
            let name = g["name"].as_str().ok_or("Missing hold instance")?;
            if g["kind"] != "INV"
                || !name.starts_with("u_hold_")
                || stages
                    .insert((target.to_owned(), i), name.to_owned())
                    .is_some()
            {
                return Err("Ambiguous hold chain".into());
            }
            cursor += 1;
        }
    }
    if tree["hold_inverters"] != cursor - first {
        return Err("Inconsistent hold count".into());
    }
    Ok(stages)
}

fn rebase_sizes(old: &Value, new: &Value, plan: &mut Value) -> Result<()> {
    if plan["mapped_sha256"] != old["electrical_eco"]["input_mapped_sha256"]
        || old["cts"]["input_mapped_sha256"] != new["cts"]["input_mapped_sha256"]
        || plan.get("split").is_some_and(|s| {
            s.as_object()
                .is_none_or(|m| m.keys().any(|k| k.starts_with("sf_hold_")))
        })
    {
        return Err("Regenerate the electrical plan for this topology".into());
    }
    // Buffers on a different root may have been given the same generated name.
    let groups = |s: &Value| -> Result<Vec<Value>> {
        Ok(s["cts"]["signal_groups"]
            .as_array()
            .ok_or("Missing signal groups")?
            .iter()
            .filter(|g| g["eco"] != true)
            .map(|g| json!([g["drivers"], g["root"], g["level"]]))
            .collect())
    };
    if groups(old)? != groups(new)? {
        return Err("Signal tree changed, regenerate sizing".into());
    }
    let dst = hold_stages(new)?;
    let mut rename = BTreeMap::new();
    for (target, name) in hold_stages(old)? {
        let current = dst.get(&target).ok_or("Lost hold target")?;
        if rename.insert(name, current).is_some() {
            return Err("Duplicate hold instance".into());
        }
    }
    let mut sizes = BTreeMap::new();
    if let Some(rows) = plan.get("resize") {
        for (key, master) in rows.as_object().ok_or("Invalid drive map")? {
            let id = rename.get(key).copied().unwrap_or(key);
            if sizes.insert(id.clone(), master.clone()).is_some() {
                return Err("Ambiguous drive mapping".into());
            }
        }
    }
    plan["resize"] = json!(sizes);
    plan["mapped_sha256"] = new["mapped_sha256"].clone();
    Ok(())
}

pub fn tune_hold(db: &Database, out: &Path, limit: usize) -> Result<Value> {
    if !(1..=64).contains(&limit) {
        return Err("Expected a 1..64 data port budget".into());
    }
    probe(db, out, limit, true)
}

pub fn tune(db: &Database, out: &Path, limit: usize) -> Result<Value> {
    probe(db, out, limit, false)
}

fn probe(db: &Database, out: &Path, limit: usize, hold: bool) -> Result<Value> {
    if phases(db) != TIMED || db.current().revision < 5 || !(1..=512).contains(&limit) {
        return Err("Expected a timed design and a 1..512 net budget".into());
    }
    let mut p = db.json(0, ASSET)?;
    if !hold && p["repeater_master"].as_str().is_none() {
        return Err("Configure a characterized repeater_master first".into());
    }
    let s = db.json(4, "artifacts/synth.json")?;
    let t = db.json(5, "timing.json")?;
    if t["binding"]["mapped_sha256"] != s["mapped_sha256"]
        || t["binding"]["stream_head"] != db.history()[4].head
        || t["binding"]["sdc_sha256"] != p["timing"]["sdc_sha256"]
        || t["binding"]["library_sha256"] != p["timing"]["library_sha256"]
    {
        return Err("Timing feedback does not match this stream".into());
    }
    let map = db.json(
        0,
        &format!("inputs/{}", p["map"].as_str().ok_or("Missing map")?),
    )?;
    let mut chains: BTreeMap<String, usize> = match p.get("hold_pairs") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| "Invalid hold chain table")?,
        None => BTreeMap::new(),
    };
    let mut ranked = if hold {
        hold_inputs(
            &s,
            &t,
            &chains,
            map["cells"]["DFF"]["pins"]["D"]
                .as_str()
                .ok_or("Missing D pin")?,
        )?
    } else {
        rank(&s, &map, &t)?
    };
    ranked.truncate(limit);
    let mut report = json!({"schema":"siliconforge.tuning.v1","base_head":db.current().head,
        "base_layout_sha256":t["binding"]["layout_sha256"],"base_status":t["status"],
        "ranked_nets":ranked,"scope":"pre_fill_timing_only","release_allowed":false,"accepted":false});
    if hold {
        report["schema"] = json!("siliconforge.hold-tuning.v1");
        report["ports_by_deficit_ns"] = report["ranked_nets"].take();
        report
            .as_object_mut()
            .ok_or("Expected feedback")?
            .remove("ranked_nets");
    }
    fs::create_dir(out).map_err(|e| e.to_string())?;
    if ranked.is_empty() {
        report["status"] = json!(if hold {
            "NO_ELIGIBLE_PORTS"
        } else {
            "NO_ELIGIBLE_NETS"
        });
    } else {
        let tech = db.json(
            0,
            &format!("inputs/{}", p["tech"].as_str().ok_or("Missing technology")?),
        )?;
        let mut recipe = json!({"preserve_tree":true});
        if hold {
            for (port, _) in ranked {
                *chains.entry(port).or_default() += 1;
            }
            p["hold_pairs"] = json!(chains);
            report["hold_pairs"] = json!(chains);
            // Changes to CTS alter the pre-sizing map. Re-synthesize the
            // candidate before reusing a prior drive plan on unchanged gates.
            if let Some(mut plan) = p.as_object_mut().and_then(|o| o.remove("electrical_eco")) {
                let path =
                    closure::materialize(db, &out.join("sizing-inputs"), &p, &tech, &recipe)?;
                let base =
                    sf_physical::fabric::stage(&path, "synth", None, &out.join("before-sizing"))?;
                rebase_sizes(&s, &base["synth"], &mut plan)?;
                p["electrical_eco"] = plan;
            }
        } else {
            let mut nets = if p.get("repeat_nets").is_some() {
                serde_json::from_value::<BTreeSet<String>>(p["repeat_nets"].clone())
                    .map_err(|_| "Expected net list")?
            } else {
                BTreeSet::new()
            };
            nets.extend(ranked.into_iter().map(|(n, _)| n));
            p["repeat_nets"] = json!(nets);
        }
        // Local cell or buffer changes shift routing pressure across panels.
        // Estimate a new allocation before routing; keep the same process and SDC.
        if tech["panel_heights"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        {
            fillrepair::fit_rows(db, out, &p, &tech, &mut recipe, 0, true)?;
            report["panel_fit"] = recipe.clone();
        }
        let trial = closure::materialize(db, &out.join("inputs"), &p, &tech, &recipe)?;
        let probe = explore(&out.join("probe"), &[trial])?;
        let z = &probe["candidates"][0];
        let ok =
            z["status"] != "ERROR" && z["input_mapped_sha256"] == s["cts"]["input_mapped_sha256"];
        let improved = if !ok {
            false
        } else if hold {
            let after = read_json(&out.join("probe/case-0/timing.json"))?;
            safe_hold(&t, &after)
        } else {
            let after = read_json(&out.join("probe/case-0/timing.json"))?;
            safe_timing(&t, &after) && LIMITS.iter().any(|k| z[*k].as_u64() < t[*k].as_u64())
        };
        report["candidate"] = z.clone();
        report["status"] = json!(if !ok {
            "UNIMPLEMENTABLE"
        } else if improved {
            "IMPROVED"
        } else {
            "REJECTED"
        });
        report["accepted"] = json!(improved);
    }
    write_json(&out.join("feedback.json"), &report)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hold_sizing_follows_endpoint_when_chain_order_changes() {
        let mut old = json!({"cts":{"buffers":0,"input_mapped_sha256":"logic","signal_groups":[],
            "hold_inverters":2,"hold_chains":[{"input":"z","pairs":1}]},
            "electrical_eco":{"input_mapped_sha256":"old"},
            "instances":[{"name":"u_hold_0_0","kind":"INV"},{"name":"u_hold_0_1","kind":"INV"}]});
        let mut new = old.clone();
        new["mapped_sha256"] = json!("after");
        new["cts"]["hold_chains"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"endpoint":"pin:q/D","input":"z","pairs":1}));
        new["cts"]["hold_inverters"] = json!(4);
        new["instances"].as_array_mut().unwrap().extend([
            json!({"name":"u_hold_1_0","kind":"INV"}),
            json!({"name":"u_hold_1_1_","kind":"INV"}),
        ]);
        let plan = json!({"mapped_sha256":"old","resize":{"u_hold_0_1":"INV4","u_nand":"NAND2"}});
        let mut updated = plan.clone();
        rebase_sizes(&old, &new, &mut updated).unwrap();
        assert_eq!(
            updated["resize"],
            json!({"u_hold_1_1_":"INV4","u_nand":"NAND2"})
        );
        assert_eq!(updated["mapped_sha256"], "after");
        old["cts"]["hold_chains"][0]["input"] = json!("lost");
        assert!(rebase_sizes(&old, &new, &mut plan.clone()).is_err());
    }
    #[test]
    fn worst_input_deficit_across_corners_excludes_non_data_and_full_chains() {
        let s = json!({"inputs":["clk","rst","a","b","c"],"clock":"clk","reset":"rst"});
        let paths: Vec<_> = [
            "port:clk", "port:rst", "port:c", "pin:q/Q", "port:a", "port:b", "port:no",
        ]
        .into_iter()
        .map(|p| json!({"startpoint":p,"slack_ns":-0.1}))
        .collect();
        let t = json!({"corners":[{"clock":"clk","hold":{"violating_endpoints":paths}},{"clock":"clk","hold":{"violating_endpoints":[{"startpoint":"port:b","slack_ns":-0.45}]}}]});
        assert_eq!(
            hold_inputs(&s, &t, &BTreeMap::from([("c".to_owned(), 16)]), "D").unwrap(),
            vec![("b".to_owned(), 0.45), ("a".to_owned(), 0.1)]
        );
    }

    #[test]
    fn hold_feedback_is_bound_to_existing_register_data_pins() {
        let s = json!({"inputs":["clk"],"clock":"clk","instances":[{"name":"ff","kind":"DFF"}]});
        let t = json!({"corners":[{"clock":"clk","hold":{"violating_endpoints":[
            {"startpoint":"pin:other/Q","id":"pin:ff/DIN","slack_ns":-0.12},
            {"startpoint":"pin:other/Q","id":"pin:ff/CLK","slack_ns":-0.9},
            {"startpoint":"pin:other/Q","id":"pin:gone/DIN","slack_ns":-1.2}
        ]}}]});
        assert_eq!(
            hold_inputs(&s, &t, &BTreeMap::new(), "DIN").unwrap(),
            vec![("pin:ff/DIN".into(), 0.12)]
        );
    }

    #[test]
    fn hold_screen_rejects_a_single_corner_regression() {
        let mut a = json!({"max_slew_violations":2,"max_cap_violations":0,"clamped_lookups":1,
          "corner":"c","setup":{"violations":0,"wns_ns":1.0,"tns_ns":0.0,"endpoints":4},
          "hold":{"violations":1,"wns_ns":-0.2,"tns_ns":-0.2,"endpoints":4}});
        a["corners"] = json!([a.clone()]);
        let mut b = a.clone();
        assert!(!safe_hold(&a, &b));
        b["hold"]["wns_ns"] = json!(-0.1);
        b["corners"][0]["hold"]["wns_ns"] = json!(-0.1);
        assert!(safe_hold(&a, &b));
        b["corners"][0]["setup"]["wns_ns"] = json!(-0.01);
        assert!(!safe_hold(&a, &b));
        b["corners"][0]["setup"]["wns_ns"] = json!(0.5);
        b["corners"][0]["hold"]["tns_ns"] = json!(-0.5);
        assert!(!safe_hold(&a, &b));
        b["corners"][0]["hold"]["tns_ns"] = json!(-0.1);
        b["corners"][0]["clamped_lookups"] = json!(2);
        assert!(!safe_hold(&a, &b));
    }

    #[test]
    fn ranking_excludes_ports_and_existing_trees() {
        let s = json!({"cts":{"buffers":0,"signal_inverters":1,"signal_groups":[{"root":"f"}]},
            "wires":["n","f","a","b"],"instances":[{"kind":"INV","pins":{"Z":"n"}}]});
        let p = json!({"cells":{"INV":{"pins":{"Y":"Z"}}}});
        let mut t = json!({"slow_pins_ps":{"s":{"net":"a","value":3,"limit":2},"b":{"net":"b","value":5,"limit":2},
            "bad":{"net":"n"},"other":{"net":"f"},"port":{"net":"input"}},"overloaded_pins_ff":{}});
        assert_eq!(
            rank(&s, &p, &t).unwrap(),
            vec![("b".into(), 2.5), ("a".into(), 1.5)]
        );
        t["slow_pins_ps"]["s"]["limit"] = json!(0);
        assert!(rank(&s, &p, &t).is_err());
    }
}
