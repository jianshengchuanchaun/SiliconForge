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

const REQUIRED_REPORTS: [&str; 7] = [
    "drc.summary",
    "drc.log",
    "drc.results",
    "lvs.report",
    "lvs.log",
    "ERC_results.rep",
    "ERC_results.asc",
];

fn report_files(checked: &Value) -> Result<&serde_json::Map<String, Value>> {
    checked["report_sha256"]
        .as_object()
        .filter(|reports| {
            reports.len() <= 64
                && REQUIRED_REPORTS
                    .iter()
                    .all(|name| reports.contains_key(*name))
                && reports.keys().all(|name| valid_name(name))
        })
        .ok_or_else(|| "Invalid or missing physical reports".into())
}

/// Recheck an archived verify revision against its original checker outputs.
/// The caller binds this revision to the active project and predecessor.
pub fn read_checked_snapshot(dir: &Path, revision: &Value, top: &Value) -> Result<Value> {
    let files = &revision["files"];
    let data = &revision["data"];
    let asset = |name: &str, pin: &Value, mb: u64| {
        if !pin.is_string() || files[name] != *pin {
            return Err(format!("Unbound verification asset: {name}"));
        }
        let bytes = read(&safe_path(dir, name)?, mb << 20)?;
        if digest(&bytes) != *pin {
            return Err(format!("Changed verification asset: {name}"));
        }
        Ok(bytes)
    };
    let raw = asset("result.json", &files["result.json"], 1)?;
    let report: Value = serde_json::from_slice(&raw).map_err(|_| "Malformed evidence")?;
    let checked = &report["checked"];
    let mut summary = check_result(&report, top)?;
    summary["drc_rules"] = checked["drc"]["rules"].clone();
    if top.as_str().is_none_or(|name| name.trim().is_empty())
        || report["run_id"]
            .as_str()
            .is_none_or(|name| name.trim().is_empty())
        || report["kit"]["reference_sha256"] != checked["layout_sha256"]
        || data["checked_sha256"] != checked["layout_sha256"]
        || data["summary"]["top"] != *top
        || data["verification"] != summary
    {
        return Err("Verification summary disagrees with the checker".into());
    }
    let reports = report_files(checked)?;
    asset("input.gds", &checked["layout_sha256"], 512)?;
    asset("source.cdl", &summary["source_sha256"], 32)?;
    for (name, pin) in reports {
        asset(&format!("checked/{name}"), pin, 128)?;
    }
    if data["layout_sha256"] != data["checked_sha256"] {
        let fill: Value =
            serde_json::from_slice(&asset("fill-report.json", &files["fill-report.json"], 1)?)
                .map_err(|_| "Malformed fill report")?;
        if !fill_matches(&fill, &data["layout_sha256"], &data["checked_sha256"]) {
            return Err("Unbound filled layout".into());
        }
    }
    Ok(summary)
}

fn fill_matches(diff: &Value, before: &Value, after: &Value) -> bool {
    diff["before"] == *before
        && diff["after"] == *after
        && diff["release_allowed"] == false
        && diff["changes"]
            .as_object()
            .is_some_and(|o| !o.is_empty() && o.values().all(|a| a[0] == 0))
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
            if !fill_matches(&diff, &prev["layout_sha256"], layout)
                || digest(&read(&safe_path(trial, "fill/out.merged.gds")?, 512 << 20)?) != *layout
            {
                return Err("Unchecked layout substitution or material loss".into());
            }
            write(&stage.join("fill-report.json"), &f)?;
        }
        let reports = report_files(checked)?;
        let dst = stage.join("checked");
        fs::create_dir(&dst).map_err(|e| e.to_string())?;
        for (name, pin) in reports {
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
