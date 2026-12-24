//! Compare bounded, pinned implementation variants before requesting a full
//! database build. No variant can change the RTL, mapping, library or SDC.
use super::*;

fn assess(
    db: &Database,
    dir: &Path,
    observe: impl FnOnce(&Value, &[u8], &str) -> Value,
) -> Result<Value> {
    let p = db.path(0, ASSET)?;
    let mut prev = None;
    for phase in ["synth", "place", "route", "stream"] {
        prev = Some(sf_physical::fabric::stage(
            &p,
            phase,
            prev.as_ref(),
            &dir.join(phase),
        )?);
    }
    let state = prev.ok_or("Missing stream")?;
    let s = &state["synth"];
    let b = &state["build"];
    let lib = read(&db.path(0, "timing-library.json")?, 32 << 20)?;
    let constraints = read(&db.path(0, "constraints.sdc")?, 1 << 20)?;
    let sdc = std::str::from_utf8(&constraints).map_err(|_| "Invalid SDC")?;
    let mut t = sf_sta::analyze_corners(s, b, &lib, sdc)?;
    if let Some(v) = t.as_object_mut().and_then(|o| o.remove("spef")) {
        let bytes = v.as_str().ok_or("Invalid SPEF")?.as_bytes();
        if t["parasitics"]["spef_sha256"] != digest(bytes) {
            return Err("Unbound SPEF".into());
        }
        write(&dir.join("routing.spef"), bytes)?;
    }
    write_json(&dir.join("timing.json"), &t)?;
    let mut rec = json!({"top":s["top"],"status":t["status"],"mapped_sha256":s["mapped_sha256"],
        "input_mapped_sha256":s["cts"]["input_mapped_sha256"],"layout_sha256":b["layout_sha256"],
        "active":b["counts"]["active"],"depth":s["cts"]["depth"],"hpwl_dbu":b["global_route"]["hpwl_dbu"],
        "wire_um":t["total_wire_um"],"period_ns":t["period_ns"],"signals":b["signals"],"bbox":b["die"],
        "skew_ns":t["clock_tree"]["skew_ns"],"spef_sha256":t["parasitics"]["spef_sha256"]});
    for k in [
        "max_cap_violations",
        "max_slew_violations",
        "clamped_lookups",
    ] {
        rec[k] = t[k].clone();
    }
    for k in ["setup", "hold"] {
        rec[k] = json!({"wns_ns":t[k]["wns_ns"],"violations":t[k]["violations"],"endpoint":t[k]["endpoint"],"corner":t[k]["corner"]});
    }
    // The routed checkpoint still contains the exact pin access geometry.
    // Additional diagnostics cannot overwrite the unmodified pre-fill STA.
    let extra = observe(&state, &lib, sdc);
    if !extra.is_null() {
        rec["sensitivity"] = extra;
    }
    Ok(rec)
}

// Prefer complete coverage, then remove electrical violations and timing
// violations. Do not reward excess setup slack at the expense of hold.
fn score(r: &Value) -> (bool, u64, u64, u64, u64, i64, u64) {
    let n = |x: &Value| x.as_u64().unwrap_or(u64::MAX / 4);
    let slack = |k: &str| r[k]["wns_ns"].as_f64().unwrap_or(-1e6);
    (
        r["status"] != "PASS",
        n(&r["max_cap_violations"]) + n(&r["max_slew_violations"]),
        n(&r["clamped_lookups"]),
        n(&r["setup"]["violations"]) + n(&r["hold"]["violations"]),
        n(&r["hold"]["violations"]),
        (-1e6 * slack("setup").min(slack("hold"))) as i64,
        n(&r["active"]),
    )
}

pub fn explore(out: &Path, projects: &[PathBuf]) -> Result<Value> {
    guided(
        out,
        projects.len(),
        |i, _| Ok(projects.get(i).cloned()),
        |_, _, _, _, _| Value::Null,
    )
}

/// Request each project only after the previous assessment. Building a
/// feedback candidate consumes the same budget as any other project.
pub(super) fn guided(
    out: &Path,
    limit: usize,
    mut source: impl FnMut(usize, &[Value]) -> Result<Option<PathBuf>>,
    mut observe: impl FnMut(usize, &Value, &Value, &[u8], &str) -> Value,
) -> Result<Value> {
    if !(1..=16).contains(&limit) {
        return Err("Expected 1..16 timed projects".into());
    }
    fs::create_dir(out).map_err(|e| e.to_string())?;
    let mut scope = None;
    let mut rows = vec![];
    for i in 0..limit {
        let Some(path) = source(i, &rows)? else {
            break;
        };
        let dir = out.join(format!("case-{i}"));
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        let db = init(&path, &dir.join("db"))?;
        if phases(&db) != TIMED {
            return Err("Exploration requires fixed timing constraints".into());
        }
        let p = db.json(0, ASSET)?;
        let mut pins = vec![
            p["timing"]["sdc_sha256"].clone(),
            p["timing"]["library_sha256"].clone(),
        ];
        for k in ["map", "library", "rtl"] {
            pins.push(p["sha256"][p[k].as_str().ok_or("Missing project asset")?].clone());
        }
        if scope.get_or_insert(pins.clone()) != &pins {
            return Err("Changed logical or timing inputs".into());
        }
        let mut rec = assess(&db, &dir, |state, lib, sdc| observe(i, &p, state, lib, sdc))
            .unwrap_or_else(|e| json!({"status":"ERROR","message":e}));
        rec["project_sha256"] = db.current().data["project_sha256"].clone();
        rec["id"] = json!(i);
        rec["release_allowed"] = json!(false);
        write_json(&dir.join("assessment.json"), &rec)?;
        rows.push(rec);
    }
    let best = rows
        .iter()
        .filter(|r| matches!(r["status"].as_str(), Some("PASS" | "FAIL" | "INCONCLUSIVE")))
        .min_by_key(|r| score(r))
        .map(|r| &r["id"]);
    let result = json!({"schema":"siliconforge.explore.v1","scope":"pre_fill_timing_only","preferred":best,"candidates":rows,"release_allowed":false});
    write_json(&out.join("exploration.json"), &result)?;
    Ok(result)
}
use std::path::PathBuf;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefer_complete_timing_over_extrapolation() {
        let ok = json!({"status":"PASS","hold":{"wns_ns":0.01},"setup":{"wns_ns":0.5}});
        let mut bad = ok.clone();
        bad["status"] = json!("INCONCLUSIVE");
        bad["hold"]["wns_ns"] = json!(1.0);
        assert!(score(&ok) < score(&bad));
        assert!(explore(Path::new("unused"), &[]).is_err());
    }

    #[test]
    fn guided_feedback_consumes_the_second_slot_and_preserves_nominal_sta() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("sf-guided-{}-{now}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut p = read_json(&root.join("counter/project.json")).unwrap();
        for key in ["rtl", "map", "library", "tech"] {
            let file = p[key].as_str().unwrap();
            fs::copy(root.join("counter").join(file), dir.join(file)).unwrap();
        }
        for (key, file) in [("library", "demo.json"), ("sdc", "counter8.sdc")] {
            let data = fs::read(root.join("sta").join(file)).unwrap();
            write(&dir.join(file), &data).unwrap();
            p["timing"][key] = json!(file);
            p["timing"][format!("{key}_sha256")] = json!(digest(&data));
        }
        let project = dir.join("project.json");
        write_json(&project, &p).unwrap();
        let mut requests = 0;
        let result = guided(
            &dir.join("probe"),
            2,
            |i, rows| {
                requests += 1;
                if i == 1 {
                    assert_eq!(rows[0]["sensitivity"]["risk"], 1);
                }
                Ok(Some(project.clone()))
            },
            |i, _, state, _, _| {
                assert!(state["build"]["pin_access"].is_array());
                json!({"risk":1-i})
            },
        )
        .unwrap();
        assert_eq!(requests, 2);
        assert_eq!(result["candidates"][1]["sensitivity"]["risk"], 0);
        assert_eq!(result["release_allowed"], false);
        let t = read_json(&dir.join("probe/case-0/timing.json")).unwrap();
        assert!(t.get("sensitivity").is_none());
        assert_eq!(t["mapped_sha256"], result["candidates"][0]["mapped_sha256"]);
        assert!(!dir.join("probe/case-2").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
