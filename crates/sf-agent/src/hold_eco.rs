//! Local wire-load ECO planning for panel-routed register data inputs.
//! Each proposal is an independent, unverified project. No timing, electrical
//! or physical result transfers from the baseline to these new layouts.
mod portfolio;
use super::*;
use std::collections::{BTreeMap, BTreeSet};
type Slacks = BTreeMap<String, f64>;

fn collect(timing: &Value, target: f64) -> Result<Slacks> {
    let mut by_net = Slacks::new();
    let mut minimum = f64::INFINITY;
    for c in timing["corners"]
        .as_array()
        .ok_or("Missing ECO corner set")?
    {
        let rows = c["hold"]["endpoint_slacks"]
            .as_array()
            .ok_or("Missing ECO detail")?;
        let mut seen = BTreeSet::new();
        if rows.is_empty() || c["hold"]["endpoints"] != rows.len() {
            return Err("Incomplete ECO detail".into());
        }
        for row in rows {
            let id = row["id"].as_str().ok_or("Missing endpoint ID")?;
            let slack = row["slack_ps"]
                .as_f64()
                .filter(|x| x.is_finite())
                .ok_or("Missing hold slack")?;
            let net = row["net"].as_str().ok_or("Missing data net")?;
            if !seen.insert(id) {
                return Err("Duplicate hold endpoint".into());
            }
            minimum = minimum.min(slack);
            if slack < target + 10. && id.starts_with("pin:") {
                by_net
                    .entry(net.to_owned())
                    .and_modify(|s| *s = s.min(slack))
                    .or_insert(slack);
            }
        }
    }
    if minimum >= target
        || timing["hold"]["wns_ns"]
            .as_f64()
            .is_none_or(|wns| (wns * 1000. - minimum).abs() > 1e-6)
    {
        return Err("No confirmed hold shortfall for this target".into());
    }
    if !by_net.values().any(|s| *s == minimum) || by_net.len() > 512 {
        return Err("Worst endpoint is not eligible, or too many near-critical nets".into());
    }
    Ok(by_net)
}

// Spread additional trunk metal away from each panel's median. This is a
// proposal, not a routing waiver. The allocator must reserve the whole span.
fn wires(
    tech: &Value,
    build: &Value,
    slacks: &Slacks,
    goal: f64,
    um_ps: f64,
) -> Result<BTreeMap<String, i64>> {
    let positive = |v: &Value| {
        v.as_i64()
            .filter(|x| (1..=1_000_000).contains(x))
            .ok_or("Expected positive grid and panel dimensions")
    };
    let dbu = positive(&tech["dbu_per_micron"])?;
    let grid = positive(&tech["grid"])?;
    let height = positive(&tech["height"])?;
    let rows = positive(&tech["panel_rows"])?;
    let base = tech["origin"][1].as_i64().ok_or("Missing core origin")?;
    let mut heights = Vec::new();
    let mut end = 0;
    if let Some(panels) = tech["panel_heights"].as_array() {
        for a in panels {
            end += positive(a)?;
            heights.push(end);
        }
    }
    let mut panels = BTreeMap::<usize, Vec<_>>::new();
    for w in build["wires"].as_array().ok_or("Missing routed baseline")? {
        if w["kind"] != "trunk" {
            continue;
        }
        let net = w["net"].as_str().ok_or("Missing trunk ID")?;
        if let Some(&slack) = slacks.get(net).filter(|s| **s < goal) {
            let [l, b, r, t]: [i32; 4] =
                serde_json::from_value(w["rect"].clone()).map_err(|_| "Bad trunk rectangle")?;
            let y = i64::from(b.midpoint(t))
                .checked_sub(base)
                .filter(|&v| v >= 0)
                .ok_or("Trunk outside panel")?;
            let panel = if heights.is_empty() {
                (y / height / rows) as usize
            } else {
                heights.partition_point(|&last| last <= y / height)
            };
            let length = ((goal - slack) * um_ps * dbu as f64 / grid as f64).ceil();
            if !(1.0..=500_000_000.0).contains(&length) || (length as i64) * grid > 500_000_000 {
                return Err("Hold demand exceeds routing budget".into());
            }
            panels.entry(panel).or_default().push((
                i64::from(l) + i64::from(r),
                net,
                length as i64 * grid,
            ));
        }
    }
    let mut ext = BTreeMap::new();
    for mut group in panels.into_values() {
        group.sort_unstable();
        let n = group.len();
        for (i, (_, net, len)) in group.into_iter().enumerate() {
            if ext
                .insert(net.to_owned(), if 2 * i < n { -len } else { len })
                .is_some()
            {
                return Err("Duplicate data trunk".into());
            }
        }
    }
    if ext.is_empty() || ext.len() != slacks.values().filter(|&&s| s < goal).count() {
        return Err("Could not resolve all selected nets to routed trunks".into());
    }
    Ok(ext)
}

/// Recompute post-fill hold slack at every corner from the verified revision.
/// Trial lengths are exploration heuristics in micrometres per ps, never
/// substitutes for extracted capacitance or recalculated timing.
pub fn plan(root: &Path, out: &Path, target_ps: f64) -> Result<Value> {
    postfill::destination(root, out)?;
    propose(root, Some(out), target_ps, false)
}

/// Calculate the same deltas in memory. No output path, no verification capability.
pub fn preview(root: &Path, target_ps: f64) -> Result<Value> {
    propose(root, None, target_ps, false)
}

pub fn portfolio(root: &Path, out: Option<&Path>, target_ps: f64) -> Result<Value> {
    if let Some(p) = out {
        postfill::destination(root, p)?;
    }
    propose(root, out, target_ps, true)
}

fn propose(root: &Path, out: Option<&Path>, target_ps: f64, multi: bool) -> Result<Value> {
    if !(1.0..=1000.).contains(&target_ps) {
        return Err("Expected a 1..1000 ps hold target".into());
    }
    let db = open(root)?;
    let p = db.json(0, ASSET)?;
    let mut tech = db.json(
        0,
        &format!("inputs/{}", p["tech"].as_str().ok_or("Missing technology")?),
    )?;
    if tech["global_route"] != true
        || !tech["panel_rows"].is_u64()
        || tech.get("hold_wire_dbu").is_some()
    {
        return Err("Choose an original globally panel-routed design".into());
    }
    let baseline = postfill::hold_endpoints(&db)?;
    let slacks = collect(&baseline, target_ps)?;
    let build = db.json(4, "artifacts/build.json")?;
    if multi {
        return portfolio::propose(&db, out, &p, &tech, &build, &baseline, target_ps);
    }
    let mut candidates = vec![];
    let mut proposals = Vec::new();
    for (id, strategy, guard, slope) in [
        ("a", "minimum_metal", 0., 4.5),
        ("b", "balanced_margin", 4., 5.5),
        ("c", "robust_margin", 8., 6.0),
    ] {
        let deltas = wires(&tech, &build, &slacks, target_ps + guard, slope)?;
        proposals.push((id, strategy, guard, slope, deltas));
    }
    if let Some(out) = out {
        fs::create_dir(out).map_err(|e| e.to_string())?;
    }
    for (id, strategy, guard, slope, deltas) in proposals {
        if out.is_none() {
            candidates.push(json!({"id":id,"strategy":strategy,"guard_ps":guard,
               "trial_um_per_ps":slope,"net_count":deltas.len(),"added_wire_dbu":deltas.values().map(|n|n.abs()).sum::<i64>(),
               "status":"PREVIEW","release_allowed":false}));
            continue;
        }
        let out = out.ok_or("Missing candidate destination")?;
        tech["hold_wire_dbu"] = json!(deltas);
        let path = closure::materialize(
            &db,
            &out.join(id),
            &p,
            &tech,
            &json!({"preserve_tree":true}),
        )?;
        let sha256 = digest(&read(&path, 1 << 20)?);
        candidates.push(json!({"id":id,"strategy":strategy,"sha256":sha256,"guard_ps":guard,
          "trial_um_per_ps":slope,"net_count":deltas.len(),"added_wire_dbu":deltas.values().map(|n|n.abs()).sum::<i64>(),
          "project":format!("{id}/project.json"),"status":"PLANNED","release_allowed":false}));
    }
    let manifest = json!({"schema":"siliconforge.hold-plan.v1","head":db.current().head,"target_ps":target_ps,
        "baseline_hold_ps":baseline["hold"]["wns_ns"].as_f64().ok_or("No hold value")?*1000.,
        "corner":baseline["hold"]["corner"],"startpoint":baseline["hold"]["startpoint"],"endpoint":baseline["hold"]["endpoint"],
        "baseline_binding":baseline["binding"],"model":"post_fill_estimate","release_allowed":false,
        "candidates":candidates,"status":"PLANNED"});
    if let Some(out) = out {
        write_json(&out.join("manifest.json"), &manifest)?;
        Ok(manifest)
    } else {
        let mut preview = manifest;
        preview["status"] = json!("PREVIEW");
        preview["dbu_per_micron"] = tech["dbu_per_micron"].clone();
        Ok(preview)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn near_critical_positive_slacks_need_complete_corner_evidence() {
        let mut t = json!({"hold":{"wns_ns":0.025},"corners":[
  {"hold":{"endpoints":2,"endpoint_slacks":[{"id":"pin:a/D","net":"d1","slack_ps":75.0},{"id":"pin:b/D","net":"d2","slack_ps":99.0}]}},
  {"hold":{"endpoints":2,"endpoint_slacks":[{"id":"pin:a/D","net":"d1","slack_ps":25.0},{"id":"pin:b/D","net":"d2","slack_ps":82.0}]}}]});
        let slacks = collect(&t, 80.).unwrap();
        assert_eq!(slacks["d1"], 25.);
        assert_eq!(slacks["d2"], 82.);
        assert!(collect(&t, 20.).is_err());
        t["corners"][0]["hold"]["endpoints"] = 3.into();
        assert!(collect(&t, 80.).is_err());
        t["corners"][0]["hold"]["endpoints"] = 2.into();
        t["corners"][1]["hold"]["endpoint_slacks"][1]["id"] = "pin:a/D".into();
        assert!(collect(&t, 80.).is_err());
    }

    #[test]
    fn wire_plan_respects_grid_panel_and_net_identity() {
        let tech = json!({"dbu_per_micron":1000,"grid":16,"height":2000,"origin":[0,100],"panel_rows":4,"panel_heights":[4,4]});
        let mut b = json!({"wires":[
 {"kind":"trunk","rect":[3000,300,5500,412],"net":"data_a"},
 {"kind":"trunk","rect":[7000,300,9000,412],"net":"data_b"}]});
        let slacks = Slacks::from([("data_a".into(), 79.5), ("data_b".into(), 79.)]);
        let x = wires(&tech, &b, &slacks, 80., 1.).unwrap();
        assert_eq!(x["data_a"], -512);
        assert_eq!(x["data_b"], 1008);
        b["wires"][1]["net"] = "data_a".into();
        assert!(wires(&tech, &b, &slacks, 80., 1.).is_err());
        b["wires"][1]["net"] = "data_unknown".into();
        assert!(wires(&tech, &b, &slacks, 80., 1.).is_err());
    }
}
