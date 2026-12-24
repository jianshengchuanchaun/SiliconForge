//! Host-only attachment of reports from an operator-trusted adapter.
//! This validates provenance and consistency. It does not authenticate a lab.
use super::*;

fn check_result(r: &Value, top: &Value) -> Result<Value> {
    let checked = &r["checked"];
    let kit = &r["kit"];
    if r["schema"] != "siliconforge.signoff.v1"
        || r["scope"] != "hierarchical_block"
        || r["mode"] != "both"
        || r["release_allowed"] != false
        || r["outcome"] != "CHECKED"
        || r["cell"] != *top
        || r["source_primary"] != *top
        || kit["cell"] != *top
        || r["input_sha256"]["input.gds"] != checked["layout_sha256"]
        || r["input_sha256"]["source.cdl"] != kit["source_sha256"]
        || checked["drc"]["evidence"]["primary"] != *top
        || checked["lvs"]["evidence"]["layout_primary"] != *top
        || checked["lvs"]["evidence"]["source_primary"] != *top
        || checked["erc"]["evidence"]["primary"] != *top
    {
        return Err("Incomplete block evidence or wrong top".into());
    }
    let mut v = json!({"run_id":r["run_id"],"source_sha256":kit["source_sha256"],
        "stack":kit["stack"],"stack_confirmed":kit["stack_confirmed"],
        "external_voltage_assumptions":r["external_voltage_assumptions"],
        "checks_not_executed":checked["drc"]["evidence"]["checks_not_executed"],
        "scope":"hierarchical_block","origin":"operator_import"});
    for k in ["drc", "lvs", "erc"] {
        let f = &checked[k];
        let count = f["count"].as_u64().ok_or("Missing result count")?;
        if f["status"] != if count == 0 { "PASS" } else { "FAIL" }
            || f["exit_code"] != 0
            || f["deck_sha256"].as_str().is_none_or(|s| s.len() != 64)
            || f["deck_sha256"] != kit["deck_hashes"][if k == "erc" { "lvs" } else { k }]
        {
            return Err(format!("Unconfirmed {k}"));
        }
        if k != "lvs" {
            let e = &f["evidence"];
            let rules = f["rules"].as_object().ok_or("Missing rules")?;
            let sum = rules
                .values()
                .try_fold(0u64, |n, v| n.checked_add(v.as_u64()?));
            if sum != Some(count)
                || e["checks_executed"].as_u64().unwrap_or(0) == 0
                || e["executed_rules_sha256"]
                    .as_str()
                    .is_none_or(|s| s.len() != 64)
                || (k == "erc"
                    && (e["checks_complete"] != true
                        || e["expected_rules_sha256"] != e["executed_rules_sha256"]
                        || e["checks_executed"] != rules.len()
                        || e["database_sha256"] != checked["report_sha256"]["ERC_results.asc"]))
            {
                return Err("Inconsistent active checks".into());
            }
            v[format!("{k}_checks")] = e["checks_executed"].clone();
        }
        v[k] = f["status"].clone();
        v[format!("{k}_count")] = json!(count);
    }
    Ok(v)
}

pub fn verify(
    db: &Database,
    expected: &str,
    report: &Path,
    report_pin: &str,
    marker_pin: &str,
) -> Result<Database> {
    if phases(db).get(db.current().revision + 1) != Some(&"verify") {
        return Err("Stream a layout before verification".into());
    }
    let bytes = read(report, 1 << 20)?;
    if digest(&bytes) != report_pin {
        return Err("Changed verification result".into());
    }
    let r: Value = serde_json::from_slice(&bytes).map_err(|_| "Malformed evidence")?;
    let dir = report.parent().ok_or("Missing run directory")?;
    let trial = dir.parent().ok_or("Missing trial directory")?;
    let prev = &db.current().data;
    let v = check_result(&r, &prev["summary"]["top"])?;
    if dir.file_name().and_then(|s| s.to_str()) != r["run_id"].as_str() {
        return Err("Wrong verification run".into());
    }
    db.commit(expected, "verify", "verification-host", |stage| {
        let checked = &r["checked"];
        let layout = &checked["layout_sha256"];
        if *layout != prev["layout_sha256"] {
            let f = read(&safe_path(trial, "fill/fill-report.json")?, 1 << 20)?;
            let diff: Value = serde_json::from_slice(&f).map_err(|_| "Invalid fill report")?;
            if diff["before"] != prev["layout_sha256"]
                || diff["after"] != *layout
                || diff["release_allowed"] != false
                || diff["changes"]
                    .as_object()
                    .is_none_or(|o| o.is_empty() || o.values().any(|a| a[0] != 0))
                || digest(&read(&safe_path(trial, "fill/out.merged.gds")?, 512 << 20)?) != *layout
            {
                return Err("Unchecked layout substitution or material loss".into());
            }
            write(&stage.join("fill-report.json"), &f)?;
        }
        let reports = checked["report_sha256"]
            .as_object()
            .ok_or("Missing report hashes")?;
        if reports.len() > 64
            || ![
                "drc.summary",
                "drc.log",
                "drc.results",
                "lvs.report",
                "lvs.log",
                "ERC_results.rep",
                "ERC_results.asc",
            ]
            .iter()
            .all(|k| reports.contains_key(*k))
        {
            return Err("Missing physical reports".into());
        }
        let dst = stage.join("checked");
        fs::create_dir(&dst).map_err(|e| e.to_string())?;
        for (name, pin) in reports {
            if !valid_name(name) {
                return Err("Invalid report name".into());
            }
            let data = read(&safe_path(dir, &format!("checked/{name}"))?, 128 << 20)?;
            if digest(&data) != *pin {
                return Err("Changed physical report".into());
            }
            write(&dst.join(name), &data)?;
        }
        for name in ["input.gds", "source.cdl"] {
            let data = read(
                &safe_path(dir, name)?,
                if name == "input.gds" {
                    512 << 20
                } else {
                    32 << 20
                },
            )?;
            if digest(&data) != r["input_sha256"][name] {
                return Err("Changed checker input".into());
            }
            write(&stage.join(name), &data)?;
        }
        write(&stage.join("result.json"), &bytes)?;
        let bytes = read(&safe_path(trial, "markers.json")?, 32 << 20)?;
        if digest(&bytes) != marker_pin {
            return Err("Changed marker manifest".into());
        }
        let m: Value = serde_json::from_slice(&bytes).map_err(|_| "Malformed markers")?;
        if m["result_sha256"] != report_pin
            || m["summary_sha256"] != reports["drc.summary"]
            || m["rdb_sha256"] != reports["drc.results"]
        {
            return Err("Unbound markers".into());
        }
        let mut index = db.json(db.current().revision, "index.json")?;
        sf_db::markers::attach(&mut index, &checked["drc"], &m["parsed"])?;
        write(&stage.join("markers.json"), &bytes)?;
        write_json(&stage.join("index.json"), &index)?;
        let mut data = prev.clone();
        data["verification"] = v;
        data["verification"]["drc_rules"] = checked["drc"]["rules"].clone();
        data["summary"] = objects::summary(&index);
        data["checked_sha256"] = layout.clone();
        Ok(data)
    })
}
