//! Feedback from a sealed timing revision. Vary the physical plan and
//! repeater tree, keeping source, technology rules, maps and constraints fixed.
//! Every accepted proposal has actually been re-synthesized, routed and timed.
//! Its pre-fill estimate cannot authorize signoff.
use super::*;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Plan {
    clock: u64,
    signal: u64,
    source: bool,
    by_register: bool,
    panels: u64,
    rows: u64,
    sites: u64,
    sweeps: u64,
    span_pct: u64,
}
impl Plan {
    fn minimum_rows(self) -> usize {
        // Short leaf branches tolerate denser banks. The measured pressure
        // may still increase individual heights before legalization.
        if !self.by_register {
            12
        } else if self.span_pct != 0 {
            6
        } else if self.signal <= 4 {
            8
        } else {
            self.rows as usize
        }
    }
    fn describe(self) -> Value {
        let mut recipe = json!({"cts_fanout":self.clock,"signal_fanout":self.signal,"source_repeaters":self.source,
          "register_panels":self.by_register,"panel_rows":self.rows,"rows":self.rows*self.panels,
          "row_sites":self.sites,"timing_sweeps":self.sweeps});
        if self.span_pct != 0 {
            recipe["register_span_pct"] = self.span_pct.into();
        }
        recipe
    }
}

/// Choose a bounded search neighborhood from the measured failure type.
/// Reuse tap pitch as the width quantum so that reserved power columns
/// remain aligned; new row plans still go through the normal legalizer.
fn propose(tech: &Value, s: &Value, t: &Value) -> Result<Vec<Plan>> {
    let field = |k: &str| tech[k].as_u64().ok_or_else(|| format!("Missing {k}"));
    let registers = s["counts"]["DFF"].as_u64().unwrap_or_default();
    if registers < 32
        || tech["global_route"] != true
        || tech["local_ports"] != true
        || tech["refine_placement"] == true
        || tech["panel_rows"].is_null()
    {
        return Ok(vec![]);
    }
    let width = field("row_sites")?;
    let pitch = tech["tap_pitch_sites"].as_u64().unwrap_or(0);
    let height = field("panel_rows")?;
    if !(4..=1024).contains(&height)
        || !(1..=50_000).contains(&width)
        || pitch > 50_000
        || registers > 32768
    {
        return Err("Invalid panel geometry or design size".into());
    }
    let setup = t["setup"]["violations"]
        .as_u64()
        .ok_or("Missing setup status")?
        > 0;
    let hold = t["hold"]["violations"]
        .as_u64()
        .ok_or("Missing hold status")?
        > 0;
    let electrical = [
        "max_slew_violations",
        "max_cap_violations",
        "clamped_lookups",
    ]
    .iter()
    .any(|k| t[*k].as_u64().is_some_and(|n| n > 0));
    if !(setup || hold || electrical) {
        return Ok(vec![]);
    }
    let mut result = vec![];
    let mut push = |clock, signal, source, by_register, panels, rows, extra, sweeps| {
        let plan = Plan {
            clock,
            signal,
            source,
            by_register,
            panels,
            rows,
            sites: width + extra * pitch,
            sweeps,
            // Wide register files can align related logic across banks.
            // Enable site targeting only for the dense low fanout trial.
            span_pct: if by_register && signal == 4 && registers > 768 {
                72
            } else {
                0
            },
        };
        if (4..=128).contains(&panels)
            && (4..=1024).contains(&rows)
            && rows * panels <= 1024
            && plan.sites <= 50_000
            && !result.contains(&plan)
        {
            result.push(plan);
        }
    };
    // Setup-limited designs need short data paths. Reorder the placement
    // frontier within panels before spending extra delay on repeaters.
    if setup {
        let banks = (registers.div_ceil(32)).clamp(4, 32);
        for (clk, data, source, n, h, w, passes) in [
            (8, 16, false, banks + 8, 20, 4, 16),
            (8, 16, false, banks + 16, 18, 4, 16),
            (8, 16, false, banks + 12, 20, 4, 16),
            (8, 16, false, banks + 8, 20, 4, 12),
            (8, 12, false, banks + 8, 20, 5, 16),
            (8, 12, false, banks + 16, 18, 6, 16),
            (8, 8, true, banks + 8, 20, 7, 16),
            (16, 16, false, banks + 8, 20, 4, 16),
        ] {
            push(clk, data, source, false, n, h, w, passes);
        }
    } else {
        // Favor local register banks and a low-fanout branching tree.
        // Small groups benefit from more banks with fewer rows per bank.
        let large = registers > 768;
        let banks = if large {
            registers.div_ceil(32).clamp(4, 64)
        } else {
            registers.div_ceil(80).clamp(1, 8) * 4
        };
        let rows = if large { height.max(18) } else { 16 };
        let extra = if large { 8 } else { 0 };
        let clk = if large { 16 } else { 11 };
        let data = if large { 8 } else { 6 };
        for (c, d, n, h, w, passes) in [
            (clk, data, banks, rows, extra, 0),
            (
                8,
                4,
                if large { banks * 2 } else { banks + 4 },
                if large { 8 } else { 16 },
                extra,
                10,
            ),
            (clk, data, banks, rows, extra, 4),
            (clk, data, banks, rows, extra, 8),
            (clk, data, banks + 2, rows, extra, 0),
            (clk, 8, banks + 4, rows, extra, 0),
            (clk, 8, banks + 2, rows, extra, 4),
            (11, 6, banks, rows + 4, extra, 8),
        ] {
            push(c, d, true, true, n, h, w, passes);
        }
    }
    Ok(result)
}

/// The input directory is always new. The technology edit is restricted to
/// placement dimensions and ordering options, never to layer or rule data.
pub(super) fn materialize(
    db: &Database,
    folder: &Path,
    p: &Value,
    tech: &Value,
    recipe: &Value,
) -> Result<PathBuf> {
    fs::create_dir(folder).map_err(|e| e.to_string())?;
    let mut project = p.clone();
    let mut physical = tech.clone();

    // A drive ECO is pinned to the exact pre-ECO mapped graph. Rebuilding
    // the clock tree with different fanout would invalidate that binding.
    if recipe["preserve_tree"] == true {
        if let Some(plan) = recipe.get("electrical_eco") {
            project["electrical_eco"] = plan.clone();
        }
        if let Some(nets) = recipe.get("repeat_nets") {
            project["repeat_nets"] = nets.clone();
        }
        for key in [
            "region_sweeps",
            "stretch_weight",
            "clock_weight",
            "net_weights",
            "rows",
            "panel_rows",
            "panel_heights",
        ] {
            if let Some(setting) = recipe.get(key) {
                if setting.is_null() {
                    physical
                        .as_object_mut()
                        .ok_or("Missing technology")?
                        .remove(key);
                } else {
                    physical[key] = setting.clone();
                }
            }
        }
    } else {
        for key in ["cts_fanout", "signal_fanout", "source_repeaters"] {
            project[key] = recipe[key].clone();
        }
        for key in [
            "rows",
            "row_sites",
            "panel_rows",
            "register_panels",
            "timing_sweeps",
        ] {
            physical[key] = recipe[key].clone();
        }
        physical
            .as_object_mut()
            .ok_or("Missing technology")?
            .remove("panel_heights");
        if let Some(span) = recipe.get("register_span_pct") {
            physical["register_span_pct"] = span.clone();
        } else {
            physical
                .as_object_mut()
                .unwrap()
                .remove("register_span_pct");
        }
        if let Some(heights) = recipe.get("panel_heights") {
            physical["panel_heights"] = heights.clone();
        }
    }
    for key in ["rtl", "map", "library", "tech"] {
        let name = p[key].as_str().ok_or("Missing project input")?;
        let source = db.path(0, &format!("inputs/{name}"))?;
        let mut bytes = read(&source, 512 << 20)?;
        if p["sha256"][name] != digest(&bytes) {
            return Err("Changed project input".into());
        }
        if key == "tech" {
            bytes = serde_json::to_vec(&physical).map_err(|e| e.to_string())?;
            project["sha256"][name] = digest(&bytes).into();
        }
        let file = folder.join(name);
        fs::create_dir_all(file.parent().ok_or("No asset directory")?)
            .map_err(|e| e.to_string())?;
        write(&file, &bytes)?;
    }
    for (key, file) in [
        ("sdc", "constraints.sdc"),
        ("library", "timing-library.json"),
    ] {
        let bytes = read(&db.path(0, file)?, 32 << 20)?;
        if digest(&bytes) != p["timing"][format!("{key}_sha256")] {
            return Err("Changed timing input".into());
        }
        write(&folder.join(file), &bytes)?;
        project["timing"][key] = file.into();
    }
    let path = folder.join("project.json");
    write_json(&path, &project)?;
    Ok(path)
}

fn summary(t: &Value) -> Value {
    let mut row = json!({"status":t["status"],"corner":t["corner"],"period_ns":t["period_ns"],
        "skew_ns":t["clock_tree"]["skew_ns"],"clamped_lookups":t["clamped_lookups"],
        "max_cap_violations":t["max_cap_violations"],"max_slew_violations":t["max_slew_violations"]});
    for mode in ["setup", "hold"] {
        let m = &t[mode];
        row[mode] = json!({"wns_ns":m["wns_ns"],"tns_ns":m["tns_ns"],"violations":m["violations"],"endpoints":m["endpoints"]});
    }
    row
}
pub(super) fn metrics(t: &Value) -> Value {
    let mut row = summary(t);
    row["corners"] = Value::Array(
        t["corners"]
            .as_array()
            .into_iter()
            .flatten()
            .map(summary)
            .collect(),
    );
    row
}
fn improved(old: &Value, new: &Value) -> bool {
    feedback::safe_timing(old, new)
        && old["period_ns"].is_number()
        && old["period_ns"] == new["period_ns"]
        && ([
            "max_cap_violations",
            "max_slew_violations",
            "clamped_lookups",
        ]
        .iter()
        .any(|k| new[*k].as_u64() < old[*k].as_u64())
            || ["setup", "hold"].iter().any(|k| {
                let (a, b) = (&old[*k], &new[*k]);
                b["violations"].as_u64() < a["violations"].as_u64()
                    || b["tns_ns"].as_f64() > a["tns_ns"].as_f64()
                    || (a["wns_ns"].as_f64() < Some(0.)
                        && b["wns_ns"].as_f64() > a["wns_ns"].as_f64())
            }))
}
pub(super) fn score(t: &Value) -> (bool, u64, u64, u64, u64) {
    let n = |v: &Value| v.as_u64().unwrap_or(u64::MAX);
    (
        t["status"] != "PASS",
        n(&t["setup"]["violations"]).saturating_add(n(&t["hold"]["violations"])),
        n(&t["max_cap_violations"]),
        n(&t["max_slew_violations"]),
        n(&t["clamped_lookups"]),
    )
}

/// Run a local physical ECO search. A separate best/project.json is created
/// only after meeting the no-regression gate in every measured corner.
pub fn tune_timing(db: &Database, out: &Path, limit: usize) -> Result<Value> {
    if phases(db) != TIMED || db.current().revision < 5 || !(1..=8).contains(&limit) {
        return Err("Expected a sealed STA revision and 1..8 candidates".into());
    }
    let p = db.json(0, ASSET)?;
    let s = db.json(4, "artifacts/synth.json")?;
    let tech = db.json(
        0,
        &format!("inputs/{}", p["tech"].as_str().ok_or("Missing technology")?),
    )?;
    let t = db.json(5, "timing.json")?;
    let binding = &t["binding"];
    if binding["stream_head"] != db.history()[4].head
        || binding["layout_sha256"] != db.history()[4].data["layout_sha256"]
        || binding["project_sha256"] != db.history()[0].data["project_sha256"]
        || binding["stage"] != "pre_fill_routing"
        || binding["mapped_sha256"] != s["mapped_sha256"]
        || binding["sdc_sha256"] != p["timing"]["sdc_sha256"]
        || binding["library_sha256"] != p["timing"]["library_sha256"]
        || t["release_allowed"] != false
        || !feedback::safe_timing(&t, &t)
    {
        return Err(
            "Expected a complete multi-corner STA report bound to this implementation".into(),
        );
    }
    let mut fixed = Vec::new();
    let electrical = [
        "max_cap_violations",
        "max_slew_violations",
        "clamped_lookups",
    ]
    .iter()
    .any(|k| t[*k].as_u64().is_some_and(|n| n > 0));
    if electrical && tech["drive_cells"].is_object() && p.get("electrical_eco").is_none() {
        let changes = sf_physical::synthesis::propose_electrical(&s, &t, &tech)?;
        let resize = ["resize", "split"]
            .iter()
            .any(|k| changes[*k].as_object().is_some_and(|x| !x.is_empty()));
        let regional = tech["global_route"] == true
            && tech["panel_rows"].is_u64()
            && tech["local_ports"] == true
            && tech["refine_placement"] != true;
        if regional {
            let mut tuned = json!({"preserve_tree":true,"region_sweeps":3,"stretch_weight":2});
            if resize {
                tuned["electrical_eco"] = changes.clone();
                fixed.push(tuned.clone());
                tuned.as_object_mut().unwrap().remove("electrical_eco");
            }
            fixed.push(tuned);
        }
        if resize {
            fixed.push(json!({"preserve_tree":true,"electrical_eco":changes}));
        }
    }
    fixed.truncate(limit);
    let mut plans = if p.get("electrical_eco").is_none()
        && p["repeater_master"].is_string()
        && s["cts"]["input_mapped_sha256"].is_string()
    {
        propose(&tech, &s, &t)?
    } else {
        vec![]
    };
    plans.truncate(limit - fixed.len());
    fs::create_dir(out).map_err(|e| e.to_string())?;
    let mut report = json!({"schema":"siliconforge.timing-tuning.v1","scope":"pre_fill_timing_only","release_allowed":false,
        "base_head":db.current().head,"base_binding":binding,"base":metrics(&t),
        "accepted":false,"status":"NO_ELIGIBLE_PLAN","candidates":[],"selected":null});
    if !plans.is_empty() || !fixed.is_empty() {
        let mut paths = vec![];
        let mut recipes = fixed;
        for plan in &plans {
            let i = recipes.len();
            let mut recipe = plan.describe();
            if plan.sweeps > 0 {
                let pilot =
                    materialize(db, &out.join(format!("estimate-{i}")), &p, &tech, &recipe)?;
                let floor = plan.minimum_rows();
                if let Ok(heights) = sf_physical::fabric::estimate_panel_heights(&pilot, floor) {
                    recipe["rows"] = heights.iter().sum::<usize>().into();
                    recipe["panel_rows"] = floor.into();
                    recipe["panel_heights"] = json!(heights);
                }
            }
            recipes.push(recipe);
        }
        for (i, recipe) in recipes.iter().enumerate() {
            paths.push(materialize(
                db,
                &out.join(format!("input-{i}")),
                &p,
                &tech,
                recipe,
            )?);
        }
        let run = explore(&out.join("probe"), &paths)?;
        let mut candidates = vec![];
        let mut selected = None;
        for (i, recipe) in recipes.iter().enumerate() {
            let mut row = run["candidates"][i].clone();
            row["plan"] = recipe.clone();
            row["accepted"] = false.into();
            if row["status"] != "ERROR" {
                let path = out.join(format!("probe/case-{i}/timing.json"));
                let bytes = read(&path, 64 << 20)?;
                let after: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                row["timing_sha256"] = digest(&bytes).into();
                row["timing"] = metrics(&after);
                let ok = row["input_mapped_sha256"] == s["cts"]["input_mapped_sha256"]
                    && row["mapped_sha256"] == after["mapped_sha256"]
                    && row["status"] == after["status"]
                    && after["release_allowed"] == false
                    && improved(&t, &after);
                row["accepted"] = ok.into();
                if ok {
                    let rank = score(&after);
                    if selected.is_none_or(|(_, best)| rank < best) {
                        selected = Some((i, rank));
                    }
                }
            }
            candidates.push(row);
        }
        report["status"] = json!(if candidates.iter().all(|c| c["status"] == "ERROR") {
            "UNIMPLEMENTABLE"
        } else {
            "REJECTED"
        });
        if let Some((i, _)) = selected {
            let project = materialize(db, &out.join("best"), &p, &tech, &recipes[i])?;
            if digest(&read(&project, 1 << 20)?) != candidates[i]["project_sha256"] {
                return Err("Selected project differs from assessed inputs".into());
            }
            report["accepted"] = true.into();
            report["selected"] = i.into();
            report["project"] = "best/project.json".into();
            report["status"] = json!(if candidates[i]["status"] == "PASS" {
                "CLOSED"
            } else {
                "IMPROVED"
            });
        }
        report["candidates"] = Value::Array(candidates);
    }
    write_json(&out.join("feedback.json"), &report)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report() -> Value {
        let mut t = json!({
            "status":"INCONCLUSIVE","period_ns":5.0,
            "max_cap_violations":1,"max_slew_violations":3,"clamped_lookups":7,
            "hold":{"wns_ns":-0.12,"tns_ns":-0.48,"endpoints":10,"violations":5},
            "setup":{"wns_ns":0.3,"tns_ns":0.0,"endpoints":10,"violations":0}
        });
        let mut slow = t.clone();
        slow["corner"] = json!("slow");
        let mut fast = t.clone();
        fast["corner"] = json!("fast");
        t["corners"] = json!([slow, fast]);
        t
    }
    #[test]
    fn acceptance_requires_measured_progress_without_a_corner_regression() {
        let base = report();
        assert!(!improved(&base, &base));
        let mut trial = base.clone();
        trial["max_cap_violations"] = json!(0);
        for i in 0..2 {
            trial["corners"][i]["max_cap_violations"] = json!(0);
        }
        assert!(improved(&base, &trial));
        let mut wrong = trial.clone();
        wrong["period_ns"] = json!(10.);
        assert!(!improved(&base, &wrong));
        let mut incomplete = trial.clone();
        incomplete["corners"][1]["setup"]["endpoints"] = json!(9);
        assert!(!improved(&base, &incomplete));
        for (name, k, v) in [
            ("hold", "tns_ns", json!(-0.6)),
            ("hold", "wns_ns", json!(-0.2)),
            ("setup", "violations", json!(1)),
        ] {
            let mut bad = trial.clone();
            bad["corners"][0][name][k] = v;
            assert!(!improved(&base, &bad));
        }
        trial["corners"][1]["max_slew_violations"] = json!(4);
        assert!(!improved(&base, &trial));
    }

    #[test]
    fn candidates_follow_actual_failure_and_respect_budget() {
        let s = json!({"counts":{"DFF":128}});
        let technology = json!({"global_route":true,"local_ports":true,"panel_rows":18,
            "row_sites":5000,"tap_pitch_sites":150});
        let mut t = report();
        let plans = propose(&technology, &s, &t).unwrap();
        assert!(!plans.is_empty() && plans.len() <= 8);
        assert!(plans[0].by_register);
        assert_eq!(plans[0].sweeps, 0);
        assert_eq!(plans[1].signal, 4);
        assert_eq!(plans[1].minimum_rows(), 8);
        assert_eq!(plans[1].sweeps, 10);
        assert_eq!(plans[1].span_pct, 0);
        let large = propose(&technology, &json!({"counts":{"DFF":1024}}), &t).unwrap();
        assert!(large[0].describe().get("register_span_pct").is_none());
        assert_eq!(large[1].span_pct, 72);
        assert_eq!(large[1].minimum_rows(), 6);
        assert_eq!(large[1].panels, 64);
        t["setup"]["violations"] = json!(2);
        let plans = propose(&technology, &s, &t).unwrap();
        assert!(plans[0].sweeps > 0 && !plans[0].by_register);
        assert!(
            plans
                .iter()
                .all(|p| p.rows * p.panels <= 1024 && p.sweeps <= 16 && p.sites <= 50000)
        );
        t["setup"]["violations"] = json!(0);
        t["hold"]["violations"] = json!(0);
        for k in [
            "max_cap_violations",
            "max_slew_violations",
            "clamped_lookups",
        ] {
            t[k] = json!(0);
        }
        assert!(propose(&technology, &s, &t).unwrap().is_empty());
    }
}
