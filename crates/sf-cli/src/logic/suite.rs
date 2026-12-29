//! CLI orchestration for offline, revision-scoped tools. All output paths are
//! host chosen and exclusive. The database belongs to the caller.
use super::*;
use sf_agent::verification;
use sf_db::write_json;

fn select(opts: &[OsString], names: &[&str]) -> Vec<OsString> {
    opts.chunks_exact(2)
        .filter(|pair| pair[0].to_str().is_some_and(|s| names.contains(&s)))
        .flatten()
        .cloned()
        .collect()
}

pub(super) fn verify(root: &Path, out: &Path, opts: &[OsString]) -> Result<Value> {
    let db = sf_agent::open(root)?;
    if !db.history().get(5).is_some_and(|r| r.stage == "sta") {
        return Err("Complete stream and STA before running this suite".into());
    }
    let rtl = verification::rtl(&db)?;
    let vectors = out.join("testbench/vectors.json");
    let stimulus = select(opts, &["--vectors", "--cycles"]);
    let use_vectors = vec![OsString::from("--vectors"), vectors.into_os_string()];
    let mut sdf = use_vectors.clone();
    sdf.extend(select(opts, &["--sdf", "--corner"]));
    let map = select(opts, &["--map"]);
    verification::new_output(root, out)?;
    let mut reports = json!({});
    for (op, input, flags) in [
        ("testbench", rtl.as_path(), &stimulus),
        ("four-rtl", rtl.as_path(), &use_vectors),
        ("equiv-synth", root, &map),
        ("four-gate", root, &use_vectors),
        ("equiv-route", root, &map),
        ("simulate-sdf", root, &sdf),
    ] {
        let folder = out.join(op);
        let mut report = launch(op, input, &folder, flags).map_err(|e| format!("{op}: {e}"))?;
        report["manifest_sha256"] = digest(&read(&folder.join("manifest.json"), 16 << 20)?).into();
        reports[op] = report;
    }
    let pin = reports["testbench"]["binding"]["vectors_sha256"]
        .as_str()
        .map(str::to_owned);
    let result = verification::summary(&db, reports, pin)?;
    if sf_agent::open(root)?.current().head != db.current().head {
        return Err("Database changed during verification".into());
    }
    write_json(&out.join("manifest.json"), &result)?;
    Ok(result)
}

pub(super) fn repair(root: &Path, out: &Path, opts: &[OsString]) -> Result<Value> {
    let reference = if opts[0] == "--reference" {
        Path::new(&opts[1])
    } else {
        root
    };
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if parent
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(reference.canonicalize().map_err(|e| e.to_string())?)
    {
        return Err("Never write into a reference database".into());
    }
    verification::new_output(root, out)?;
    let diag = out.join("diagnosis");
    let mut result = launch("repair-logic", root, &diag, opts)?;
    result["schema"] = "siliconforge.repair-run.v1".into();
    result["files"] =
        json!({"diagnosis/manifest.json":digest(&read(&diag.join("manifest.json"),16<<20)?)});
    if result["status"] == "REPAIRED" && result["full_checkpoint"] == true {
        let fixed = diag.join("repaired");
        let post = verification::restream(&fixed, reference)?;
        result["status"] = if post["timing_status"] == "FAIL" {
            "TIMING_FAILED"
        } else if post["reference_gds_match"] == true && post["timing_status"] == "PASS" {
            "REVERIFIED"
        } else {
            "REPAIRED"
        }
        .into();
        result["restream"] = post;
        result["repaired_db"] = "diagnosis/repaired".into();
    }
    write_json(&out.join("manifest.json"), &result)?;
    Ok(result)
}
