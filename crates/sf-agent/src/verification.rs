//! Cross-stage verification. A single result never promotes the design to signoff.
use super::*;
use std::path::PathBuf;

pub fn new_output(root: &Path, out: &Path) -> Result<()> {
    let input = root.canonicalize().map_err(|e| e.to_string())?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent.canonicalize().map_err(|e| e.to_string())?;
    if out.file_name().is_none() || parent.starts_with(input) {
        return Err("Choose a new verification directory outside the database".into());
    }
    fs::create_dir(out).map_err(|e| e.to_string())
}

pub fn rtl(db: &Database) -> Result<PathBuf> {
    let p = db.json(0, ASSET)?;
    let key = p["rtl"].as_str().ok_or("Missing RTL path")?;
    let name = format!("inputs/{key}");
    if p["sha256"][key] != digest(&db.asset(0, &name, 1 << 20)?) {
        return Err("RTL input mismatch".into());
    }
    db.path(0, &name)
}

/// Recompute the logic verdict from the six constituent check summaries.
pub fn logic_status(results: &Value) -> &'static str {
    let mut complete = true;
    for (op, expected) in [
        ("testbench", "GENERATED"),
        ("four-rtl", "PASS"),
        ("equiv-synth", "EQUIVALENT"),
        ("four-gate", "PASS"),
        ("equiv-route", "EQUIVALENT"),
        ("simulate-sdf", "PASS"),
    ] {
        let r = &results[op];
        if matches!(r["status"].as_str(), Some("FAIL" | "DIFFERENT")) {
            return "FAIL";
        }
        complete &= r["status"] == expected
            && match expected {
                "PASS" => {
                    r["comparisons"].as_u64().is_some_and(|n| n > 0)
                        && r["mismatches"] == 0
                        && if op == "simulate-sdf" {
                            r["timing_violations"] == 0 && r["coverage_pct"].as_f64() == Some(100.)
                        } else {
                            r["unknown_samples"] == 0
                        }
                }
                "EQUIVALENT" => {
                    r["proved"].as_u64().is_some_and(|n| n > 0) && r["proved"] == r["comparisons"]
                }
                _ => r["cycles"].as_u64().is_some_and(|n| n > 0),
            };
    }
    if complete { "PASS" } else { "INCONCLUSIVE" }
}

/// A checker pass needs a matching zero count. The caller binds the input GDS.
pub fn physical_status(v: &Value) -> &'static str {
    let mut pass = true;
    for key in ["drc", "lvs", "erc"] {
        if v[key] == "FAIL" {
            return "FAIL";
        }
        pass &= v[key] == "PASS" && v[format!("{key}_count")] == 0;
    }
    if pass { "PASS" } else { "NOT_VERIFIED" }
}

fn review_reasons(s: &Value) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    let v = &s["verification"];
    if v["stack_confirmed"] != true {
        reasons.push("STACK_UNCONFIRMED");
    }
    if v["checks_not_executed"] != 0 {
        reasons.push("RULE_COVERAGE_UNCONFIRMED");
    }
    if !s["checked_sha256"].is_string() || s["layout_sha256"] != s["checked_sha256"] {
        reasons.push("ROUTED_TIMING_DIFFERS_FROM_CHECKED_LAYOUT");
    }
    reasons
}

/// Only accept results from this exact RTL and revision chain. Aggregate
/// finite-vector outcomes separately from physical checks and timing.
pub fn summary(db: &Database, checks: Value, vector_pin: Option<String>) -> Result<Value> {
    let s = status(db);
    let h = db.history();
    if h.len() < 6 || h[5].stage != "sta" {
        return Err("A routed, timed checkpoint is required".into());
    }
    let rtl_pin = digest(&read(&rtl(db)?, 1 << 20)?);
    let mut manifests = serde_json::Map::new();
    let mut brief = serde_json::Map::new();
    for (name, stage, n) in [
        ("testbench", "bench", 0),
        ("four-rtl", "rtl", 0),
        ("equiv-synth", "syn", 1),
        ("four-gate", "gate", 1),
        ("equiv-route", "route", 3),
        ("simulate-sdf", "sdf", 3),
    ] {
        let v = &checks[name];
        if v["stage"] != stage
            || v["top"] != s["top"]
            || v["release_allowed"] != false
            || v["binding"]["rtl_sha256"] != rtl_pin
            || n > 0 && v["binding"]["stage_head"] != h[n].head
            || name == "simulate-sdf" && v["binding"]["timing_head"] != h[5].head
        {
            return Err(format!("Unbound report: {name}"));
        }
        if matches!(stage, "rtl" | "gate" | "sdf")
            && (v["binding"]["vectors_sha256"] != checks["testbench"]["files"]["vectors.json"]
                || v["cycles"] != checks["testbench"]["cycles"])
        {
            return Err("Simulation input changed between stages".into());
        }
        let info = [
            "stage",
            "status",
            "cycles",
            "comparisons",
            "proved",
            "mismatches",
            "unknown_samples",
            "expected_samples",
            "coverage_pct",
            "corner",
            "timing_violations",
            "clock_sink_errors",
            "first_violation",
            "first_mismatch",
            "reason",
            "findings",
            "events",
            "iopaths",
            "interconnects",
            "setupholds",
        ]
        .into_iter()
        .filter_map(|key| v.get(key).map(|val| (key.to_owned(), val.clone())))
        .collect::<serde_json::Map<_, _>>();
        brief.insert(name.into(), Value::Object(info));
        manifests.insert(
            format!("{name}/manifest.json"),
            v["manifest_sha256"].clone(),
        );
    }
    let logic = logic_status(&checks);
    let physical = physical_status(&s["verification"]);
    let timing = &s["timing"]["status"];
    let reasons = if physical == "PASS" {
        review_reasons(&s)
    } else {
        vec![]
    };
    let overall = if logic == "FAIL" || timing == "FAIL" || physical == "FAIL" {
        "FAIL"
    } else if logic == "PASS" && timing == "PASS" && physical == "PASS" {
        if reasons.is_empty() {
            "CHECKS_PASSED"
        } else {
            "REVIEW_REQUIRED"
        }
    } else {
        "INCONCLUSIVE"
    };
    Ok(
        json!({"schema":"siliconforge.verification-suite.v1","stage":"suite","top":s["top"],
        "binding":{"db_head":s["head"],"stage_head":h[3].head,"timing_head":h[5].head,
        "project_sha256":s["project_sha256"],"rtl_sha256":rtl_pin,"vectors_sha256":vector_pin,
        "replay_vectors_sha256":checks["testbench"]["files"]["vectors.json"],
        "layout_sha256":s["layout_sha256"],"checked_sha256":s["checked_sha256"]},
        "status":overall,"logic_status":logic,"timing_status":timing,"physical_status":physical,
        "review_reasons":reasons,"timing_scope":"pre_fill_routing",
        "checks":brief,"verification":s["verification"],"timing":s["timing"],"files":manifests,
        "cycles":checks["testbench"]["cycles"],"human_approval":"PENDING","release_allowed":false}),
    )
}

/// Continue the repaired checkpoint through Rust stream-out and STA. A bitwise
/// comparison is against the trusted reference, never a borrowed signoff status.
pub fn restream(repaired: &Path, reference: &Path) -> Result<Value> {
    let fixed = open(repaired)?;
    let source = open(reference)?;
    if fixed.current().revision != 3
        || source.current().revision < 3
        || fixed.current().head != source.history()[3].head
    {
        return Err("Restored checkpoint differs from the approved reference".into());
    }
    let stream = step(&fixed, &fixed.current().head, "stream", "repair-agent")?;
    let expected = source.history().get(4).map(|r| &r.data["layout_sha256"]);
    let layout = &stream.current().data["layout_sha256"];
    if !layout.is_string() || expected.is_some_and(|p| p != layout) {
        return Err("Rebuilt GDS differs from the reference".into());
    }
    let latest = if phases(&stream) == TIMED {
        step(&stream, &stream.current().head, "sta", "repair-agent")?
    } else {
        stream
    };
    let s = status(&latest);
    Ok(
        json!({"head":s["head"],"layout_sha256":s["layout_sha256"],"reference_gds_match":expected.map(|_|true),
        "timing_status":s["timing"]["status"],"timing":s["timing"],"verification":s["verification"],"release_allowed":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coverage_and_layout_changes_require_review() {
        let mut s = json!({"layout_sha256":"a","checked_sha256":"b","verification":{
            "stack_confirmed":false,"checks_not_executed":1}});
        assert_eq!(review_reasons(&s).len(), 3);
        s["verification"] = json!({"stack_confirmed":true,"checks_not_executed":0});
        assert_eq!(review_reasons(&s).len(), 1);
        s["checked_sha256"] = json!("a");
        assert!(review_reasons(&s).is_empty());
    }
    #[test]
    fn independent_failures_and_unknowns_block_green() {
        let mut v = json!({"testbench":{"status":"GENERATED","cycles":32}});
        for n in ["four-rtl", "four-gate", "simulate-sdf"] {
            v[n] = json!({"status":"PASS","comparisons":32,"mismatches":0,"unknown_samples":0,"timing_violations":0,"coverage_pct":100.0});
        }
        for n in ["equiv-synth", "equiv-route"] {
            v[n] = json!({"status":"EQUIVALENT","proved":7,"comparisons":7});
        }
        assert_eq!(logic_status(&v), "PASS");
        for (key, field, value) in [
            ("four-rtl", "unknown_samples", json!(1)),
            ("four-gate", "comparisons", json!(0)),
            ("equiv-route", "proved", json!(5)),
            ("simulate-sdf", "timing_violations", json!(1)),
            ("simulate-sdf", "coverage_pct", json!(99.)),
        ] {
            let mut copy = v.clone();
            copy[key][field] = value;
            assert_eq!(logic_status(&copy), "INCONCLUSIVE");
        }
        v["equiv-route"]["status"] = "DIFFERENT".into();
        assert_eq!(logic_status(&v), "FAIL");
        assert_eq!(physical_status(&unverified()), "NOT_VERIFIED");
        assert_eq!(physical_status(&json!({"lvs":"FAIL"})), "FAIL");
    }
}
