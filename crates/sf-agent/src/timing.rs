//! Bind timing inputs before any agent can start implementation.
//! A timing result describes an analysis corner, not physical verification.
use super::*;

pub(super) fn snapshot(p: &Value, parent: &Path, dir: &Path) -> Result<bool> {
    let Some(t) = p.get("timing") else {
        return Ok(false);
    };
    if t.as_object().map(|a| a.len()) != Some(4) {
        return Err("Expected four timing input fields".into());
    }
    for (key, dest) in [
        ("library", "timing-library.json"),
        ("sdc", "constraints.sdc"),
    ] {
        let path = safe_path(parent, t[key].as_str().ok_or("Expected timing path")?)?;
        let bytes = read(&path, if key == "library" { 32 << 20 } else { 1 << 20 })?;
        if bytes.is_empty() || t[format!("{key}_sha256")] != digest(&bytes) {
            return Err(format!("Changed timing {key}"));
        }
        write(&dir.join(dest), &bytes)?;
    }
    Ok(true)
}
pub(super) fn run(db: &Database, dir: &Path) -> Result<Value> {
    let prev = db.current();
    if prev.stage != "stream" || phases(db) != TIMED {
        return Err("Timing requires pinned configuration and routed design".into());
    }
    let source = db.json(4, "state.json")?;
    let library = read(&db.path(0, "timing-library.json")?, 32 << 20)?;
    let sdc = read(&db.path(0, "constraints.sdc")?, 1 << 20)?;
    let spec = db.json(0, ASSET)?;
    if digest(&library) != spec["timing"]["library_sha256"]
        || digest(&sdc) != spec["timing"]["sdc_sha256"]
    {
        return Err("Timing constraints or library changed".into());
    }
    let mut report = sf_sta::analyze_corners(
        &source["synth"],
        &source["build"],
        &library,
        std::str::from_utf8(&sdc).map_err(|_| "Expected UTF-8 SDC")?,
    )?;
    if report["schema"] != "siliconforge.sta.v1"
        || report["top"] != source["synth"]["top"]
        || report["release_allowed"] != false
        || !matches!(
            report["status"].as_str(),
            Some("PASS" | "FAIL" | "INCONCLUSIVE")
        )
    {
        return Err("Invalid timing handoff".into());
    }
    report["binding"] = json!({"stream_head":prev.head,"project_sha256":prev.data["project_sha256"],
       "mapped_sha256":source["synth"]["mapped_sha256"],"layout_sha256":prev.data["layout_sha256"],
       "library_sha256":digest(&library),"sdc_sha256":digest(&sdc),"stage":"pre_fill_routing"});
    let mut data = prev.data.clone();
    let mut brief = json!({});
    for key in [
        "status",
        "schema",
        "corner",
        "period_ns",
        "clock",
        "binding",
        "limitations",
        "release_allowed",
    ] {
        brief[key] = report[key].clone();
    }
    for k in ["setup", "hold"] {
        brief[k] = json!({"wns_ns":report[k]["wns_ns"],"tns_ns":report[k]["tns_ns"],
            "violations":report[k]["violations"],"endpoints":report[k]["endpoints"]});
    }
    for k in [
        "lookups",
        "clamped_lookups",
        "max_cap_violations",
        "max_slew_violations",
        "synthetic",
        "estimated",
        "wire_ff_per_um",
        "nominal_v",
        "nominal_c",
        "source_sha256",
        "total_wire_um",
    ] {
        brief[k] = report[k].clone();
    }
    if let Some(spef) = report.as_object_mut().and_then(|r| r.remove("spef")) {
        let raw = spef.as_str().ok_or("Expected a SPEF string")?.as_bytes();
        if raw.is_empty()
            || raw.len() > 32 << 20
            || report["parasitics"]["spef_sha256"] != digest(raw)
        {
            return Err("Inconsistent extracted SPEF".into());
        }
        write(&dir.join("routing.spef"), raw)?;
        brief["parasitics"] = report["parasitics"].clone();
        brief["clock_tree"] = report["clock_tree"].clone();
        let corners = report["corners"]
            .as_array()
            .ok_or("Missing timing corners")?;
        if corners.is_empty() {
            return Err("No timing conditions".into());
        }
        brief["corners"] = Value::Array(
            corners
                .iter()
                .map(|c| {
                    json!({"corner":c["corner"],"status":c["status"],
            "nominal_c":c["nominal_c"],"nominal_v":c["nominal_v"],"clock_tree":c["clock_tree"],
            "setup_ns":c["setup"]["wns_ns"],"hold_ns":c["hold"]["wns_ns"],
            "clamped_lookups":c["clamped_lookups"],"max_cap_violations":c["max_cap_violations"],
            "max_slew_violations":c["max_slew_violations"]})
                })
                .collect(),
        );
        for mode in ["setup", "hold"] {
            brief[mode]["corner"] = report[mode]["corner"].clone();
        }
    }
    let mut index = db.json(4, "index.json")?;
    for k in ["setup", "hold"] {
        let path = report[k]["critical_path"]
            .as_array()
            .ok_or("Missing critical path")?;
        if path.is_empty() {
            return Err("Empty critical path".into());
        }
        let mut links = Vec::new();
        for vertex in path {
            let id = vertex["id"].as_str().ok_or("Missing critical object")?;
            if !index["objects"][id].is_object() {
                return Err(format!("Timing path refers to unknown object {id}"));
            }
            links.push(id)
        }
        let key = format!("timing:{k}");
        brief[k]["endpoint"] = report[k]["endpoint"].clone();
        index["objects"][key] = json!({"name":k,"kind":"timing","links":links,"endpoint":report[k]["endpoint"],
                "wns_ns":report[k]["wns_ns"],"tns_ns":report[k]["tns_ns"],"violations":report[k]["violations"],
                "period_ns":report["period_ns"],"corner":report[k]["corner"],"estimated":true});
    }
    index["counts"]["timing"] = json!(2);
    index["total_objects"] = json!(
        index["objects"]
            .as_object()
            .ok_or("Missing timing design")?
            .len()
    );
    data["summary"] = objects::summary(&index);
    data["timing"] = brief;
    write_json(&dir.join("timing.json"), &report)?;
    write_json(&dir.join("index.json"), &index)?;
    Ok(data)
}
