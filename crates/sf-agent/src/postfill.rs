//! A derived analysis beside a sealed verification revision. Never advance or
//! rewrite the physical verification head to store an RC estimate.
use super::*;

const LIMIT: u64 = 512 << 20;
fn close(x: f64, y: f64) -> bool {
    (x - y).abs() <= 1e-8 * x.abs().max(y.abs()).max(1.)
}
fn cap(v: &Value) -> Result<f64> {
    v["parasitics"]["total_cap_ff"]
        .as_f64()
        .filter(|x| x.is_finite() && *x > 0.)
        .ok_or_else(|| "Invalid interconnect capacitance".into())
}

fn summary(t: &Value) -> Value {
    let mut brief = json!({});
    for key in [
        "status",
        "corner",
        "period_ns",
        "synthetic",
        "estimated",
        "parasitics",
        "max_cap_violations",
        "max_slew_violations",
        "clamped_lookups",
        "clock_tree",
    ] {
        brief[key] = t[key].clone();
    }
    for k in ["setup", "hold"] {
        brief[k] = json!({"wns_ns":t[k]["wns_ns"],"tns_ns":t[k]["tns_ns"],"violations":t[k]["violations"],"endpoints":t[k]["endpoints"],"corner":t[k]["corner"]});
    }
    brief
}

fn check_corners(a: &Value, b: &Value) -> Result<()> {
    let first = a["corners"].as_array().ok_or("Missing baseline corners")?;
    let last = b["corners"].as_array().ok_or("Missing extracted corners")?;
    if first.is_empty() || first.len() != last.len() {
        return Err("Changed STA corner set".into());
    }
    for (old, new) in first.iter().zip(last) {
        for k in [
            "corner",
            "period_ns",
            "library_sha256",
            "mapped_sha256",
            "sdc_sha256",
            "synthetic",
            "instances",
            "timed_nets",
        ] {
            if old[k].is_null() || old[k] != new[k] {
                return Err(format!("Different timing input: {k}"));
            }
        }
        for k in ["setup", "hold"] {
            if !old[k]["endpoints"].is_u64() || old[k]["endpoints"] != new[k]["endpoints"] {
                return Err("Endpoint coverage changed".into());
            }
        }
        if new["release_allowed"] != false
            || new["estimated"] != true
            || old["parasitics"]["sections"] != new["parasitics"]["sections"]
            || !close(
                old["parasitics"]["total_res_ohm"]
                    .as_f64()
                    .ok_or("Missing baseline R")?,
                new["parasitics"]["total_res_ohm"]
                    .as_f64()
                    .ok_or("Missing extracted R")?,
            )
        {
            return Err("Unrelated extraction changes".into());
        }
    }
    Ok(())
}

pub(super) fn destination(root: &Path, out: &Path) -> Result<()> {
    let src = root.canonicalize().map_err(|_| "Missing database")?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| "Choose an existing output parent")?;
    if out.try_exists().map_err(|_| "Cannot inspect output")?
        || parent.starts_with(&src)
        || parent
            .ancestors()
            .any(|p| p.join("r0/manifest.json").is_file())
    {
        return Err("Use a new directory outside the database".into());
    }
    Ok(())
}

struct Analysis {
    manifest: Value,
    timing: Value,
    extraction: Value,
    spef: Vec<u8>,
    matrix: Option<Value>,
}

fn analyze(db: &Database) -> Result<Analysis> {
    analyze_mode(db, false)
}
pub(super) fn hold_endpoints(db: &Database) -> Result<Value> {
    analyze_mode(db, true).map(|a| a.timing)
}
fn analyze_mode(db: &Database, diagnostics: bool) -> Result<Analysis> {
    analyze_inputs(db, diagnostics, None)
}

pub(super) fn mcmm(
    db: &Database,
    target: sf_sta::mcmm::Targets,
    alternate: Option<&str>,
) -> Result<Value> {
    let analysis = analyze_inputs(db, false, Some((target, alternate)))?;
    let mut matrix = analysis.matrix.ok_or("Missing MCMM result")?;
    matrix["binding"] = analysis.manifest["binding"].clone();
    matrix["physical"] = analysis.manifest["physical"].clone();
    matrix["functional_files"] = analysis.manifest["files"].clone();
    Ok(matrix)
}

fn analyze_inputs(
    db: &Database,
    diagnostics: bool,
    target: Option<(sf_sta::mcmm::Targets, Option<&str>)>,
) -> Result<Analysis> {
    let r = db.current();
    if r.stage != "verify"
        || r.revision != 6
        || r.data["timing"]["binding"]["stage"] != "pre_fill_routing"
    {
        return Err("A verified and timed block with bound fill evidence is required".into());
    }
    let before = db.json(5, "timing.json")?;
    let layout = &r.data["layout_sha256"];
    let checked = &r.data["checked_sha256"];
    let v = &r.data["verification"];
    let fill = db.asset(6, "fill-report.json", 1 << 20)?;
    let changes: Value = serde_json::from_slice(&fill).map_err(|_| "Invalid fill report")?;
    let gds = db.asset(6, "input.gds", LIMIT)?;
    let kit = db.json(6, "result.json")?;
    let spef = db.asset(5, "routing.spef", 64 << 20)?;
    if layout == checked
        || changes["before"] != *layout
        || changes["after"] != *checked
        || changes["release_allowed"] != false
        || kit["checked"]["layout_sha256"] != *checked
        || kit["run_id"] != v["run_id"]
        || kit["outcome"] != "CHECKED"
        || kit["release_allowed"] != false
        || digest(&gds) != *checked
        || before["binding"]["stream_head"] != db.history()[4].head
        || before["binding"]["layout_sha256"] != *layout
        || before["parasitics"]["spef_sha256"] != digest(&spef)
    {
        return Err("Fill, verification and route evidence differ".into());
    }
    let spec = db.json(0, ASSET)?;
    let tech_key = spec["tech"].as_str().ok_or("Missing technology")?;
    let tech = db.asset(0, &format!("inputs/{tech_key}"), 2 << 20)?;
    let lib = db.asset(0, "timing-library.json", 32 << 20)?;
    let sdc = db.asset(0, "constraints.sdc", 1 << 20)?;
    let sdc = std::str::from_utf8(&sdc).map_err(|_| "Invalid SDC")?;
    let synth = db.json(4, "artifacts/synth.json")?;
    let raw = db.asset(4, "artifacts/build.json", LIMIT)?;
    // The public build export omits pin_access. Restore it from the sealed
    // stream state that produced the original timing trees.
    let mut state = db.json(4, "state.json")?;
    let build = state["build"].take();
    if build["pin_access"].as_array().is_none_or(Vec::is_empty)
        || build["mapped_sha256"] != synth["mapped_sha256"]
        || state["synth"]["mapped_sha256"] != synth["mapped_sha256"]
    {
        return Err("Missing bound pin access".into());
    }
    drop(state);
    let library: Value = serde_json::from_slice(&lib).map_err(|_| "Invalid corner bundle")?;
    if spec["sha256"][tech_key] != digest(&tech)
        || build["layout_sha256"] != *layout
        || before["binding"]["mapped_sha256"] != synth["mapped_sha256"]
        || before["binding"]["project_sha256"] != r.data["project_sha256"]
        || before["binding"]["sdc_sha256"] != digest(sdc.as_bytes())
        || before["binding"]["library_sha256"] != digest(&lib)
    {
        return Err("Timing inputs do not match the implementation".into());
    }
    let extra = sf_physical::postfill::extract(&raw, &tech, &library["rc"], &gds, &fill)?;
    let sum = extra.by_net.values().sum::<f64>();
    if !close(sum, extra.by_wire.values().sum())
        || !close(
            sum,
            extra.report["total_delta_ff"]
                .as_f64()
                .ok_or("Missing delta")?,
        )
        || extra.report["checked_sha256"] != *checked
        || extra.report["release_allowed"] != false
    {
        return Err("Inconsistent fill capacitance accounting".into());
    }
    let mut matrix = None;
    let mut after = if let Some((target, alternate)) = target {
        let (original, report) = if let Some(second) = alternate {
            sf_sta::mcmm::paired_after_fill(
                &synth,
                &build,
                &lib,
                [sdc, second],
                &extra.by_wire,
                target,
            )?
        } else {
            sf_sta::mcmm::analyze_after_fill(&synth, &build, &lib, sdc, extra.by_wire, target)?
        };
        matrix = Some(report);
        original
    } else if diagnostics {
        sf_sta::analyze_for_hold_eco(&synth, &build, &lib, sdc, Some(extra.by_wire))?
    } else {
        sf_sta::analyze_after_fill(&synth, &build, &lib, sdc, extra.by_wire)?
    };
    check_corners(&before, &after)?;
    let text = after
        .as_object_mut()
        .and_then(|o| o.remove("spef"))
        .ok_or("No post-fill SPEF")?;
    let text = text.as_str().ok_or("Bad post-fill SPEF")?.as_bytes();
    if !close(cap(&after)?, cap(&before)? + sum)
        || after["parasitics"]["spef_sha256"] != digest(text)
        || text.len() as u64 > 64 << 20
        || text.is_empty()
        || (sum > 0. && text == spef.as_slice())
    {
        return Err("Post-fill SPEF or capacitance mismatch".into());
    }
    let pex = serde_json::to_vec(&extra.report).map_err(|e| e.to_string())?;
    let mut binding = before["binding"].clone();
    binding["stage"] = json!("post_fill_estimate");
    binding["verify_head"] = json!(r.head);
    binding["checked_sha256"] = checked.clone();
    binding["fill_sha256"] = json!(digest(&fill));
    binding["pex_sha256"] = json!(digest(&pex));
    binding["run_id"] = v["run_id"].clone();
    after["binding"] = binding.clone();
    let timing = serde_json::to_vec(&after).map_err(|e| e.to_string())?;
    let physical = ["drc", "lvs", "erc"].iter().all(|k| v[*k] == "PASS");
    let status = if physical && after["status"] == "PASS" {
        "CHECKS_PASSED"
    } else {
        "REVIEW"
    };
    let result = json!({"schema":"siliconforge.postfill.v1","status":status,"binding":binding,
        "top":after["top"],"estimated":true,"release_allowed":false,"human_approval":"PENDING","waivers_applied":0,
        "physical":{"drc":v["drc"],"lvs":v["lvs"],"erc":v["erc"],"stack_confirmed":v["stack_confirmed"]},
        "pre":summary(&before),"post":summary(&after),"total_delta_ff":sum,
        "files":{"postfill.spef":digest(text),"timing.json":digest(&timing),"extraction.json":digest(&pex)}});
    Ok(Analysis {
        manifest: result,
        timing: after,
        extraction: extra.report,
        spef: text.to_vec(),
        matrix,
    })
}

pub fn postfill(root: &Path, out: &Path) -> Result<Value> {
    destination(root, out)?;
    let a = analyze(&open(root)?)?;
    fs::create_dir(out).map_err(|_| "Cannot reserve a new post-fill directory")?;
    write(&out.join("postfill.spef"), &a.spef)?;
    for (name, data) in [
        ("extraction.json", &a.extraction),
        ("timing.json", &a.timing),
    ] {
        let bytes = serde_json::to_vec(data).map_err(|e| e.to_string())?;
        if a.manifest["files"][name] != digest(&bytes) {
            return Err("Post-fill artifact changed before export".into());
        }
        write(&out.join(name), &bytes)?;
    }
    write_json(&out.join("manifest.json"), &a.manifest)?;
    Ok(a.manifest)
}

/// Re-extract directly from immutable inputs. A sidecar supplied by a caller
/// must never be trusted as authority to change a netlist.
pub fn tune_postfill(root: &Path, out: &Path, limit: usize) -> Result<Value> {
    if !(1..=8).contains(&limit) {
        return Err("Expected 1..8 timing candidates".into());
    }
    destination(root, out)?;
    let db = open(root)?;
    let analysis = analyze(&db)?;
    if ["drc", "lvs", "erc"]
        .iter()
        .any(|k| analysis.manifest["physical"][*k] != "PASS")
    {
        return Err("Resolve physical violations before timing repair".into());
    }
    super::fillrepair::tune_postfill(&db, out, limit, &analysis.timing, &analysis.extraction)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn postfill_rejects_different_endpoint_or_sdc() {
        let corner = json!({"corner":"c1","period_ns":2.0,"sdc_sha256":"s","library_sha256":"l",
            "mapped_sha256":"m","synthetic":true,"estimated":true,"release_allowed":false,
            "instances":14,"timed_nets":15,"setup":{"endpoints":2},"hold":{"endpoints":2},
            "parasitics":{"sections":28,"total_res_ohm":9.0}});
        let a = json!({"corners":[corner]});
        check_corners(&a, &a).unwrap();
        let mut b = a.clone();
        b["corners"][0]["setup"]["endpoints"] = json!(1);
        assert!(check_corners(&a, &b).is_err());
        b = a.clone();
        b["corners"][0]["sdc_sha256"] = json!("changed");
        assert!(check_corners(&a, &b).is_err());
        assert!(check_corners(&a, &json!({"corners":[]})).is_err());
    }
}
