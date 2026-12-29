use super::*;
use std::collections::BTreeSet;
/// Accept either a single NLDM file or a bundle of independently characterized corners.
pub fn analyze_corners(synth: &Value, build: &Value, library: &[u8], sdc: &str) -> Result<Value> {
    bundle(synth, build, library, sdc, None, false, None)
}

/// Rebuild each distributed RC tree with measured fill neighbors on its wires.
/// Do not permit a fall back to lumped, single-corner timing.
pub fn analyze_after_fill(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    fill: WireCaps,
) -> Result<Value> {
    bundle(synth, build, library, sdc, Some(fill), false, None)
}

/// Retain all hold slacks, including positive near-critical endpoints. This
/// mode leaves the clock uncertainty, SDC and NLDM interpolation unchanged.
pub fn analyze_for_hold_eco(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    fill: Option<WireCaps>,
) -> Result<Value> {
    bundle(synth, build, library, sdc, fill, true, None)
}
pub(super) fn bundle(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    fill: Option<WireCaps>,
    endpoints_for_eco: bool,
    goals: Option<mcmm::Targets>,
) -> Result<Value> {
    if fill
        .as_ref()
        .is_some_and(|caps| caps.is_empty() || caps.values().any(|v| !v.is_finite() || *v < 0.0))
    {
        return Err("Missing or invalid fill capacitance".into());
    }
    if library.len() > 32 * 1024 * 1024 {
        return Err("Oversized timing input".into());
    }
    let raw: Value = serde_json::from_slice(library).map_err(|e| e.to_string())?;
    if raw["schema"] != "siliconforge.sta-corners.v1" {
        if fill.is_some() || endpoints_for_eco {
            return Err("Post-fill timing requires a corner bundle with RC".into());
        }
        return analyze(synth, build, library, sdc);
    }
    let mut config: rc::Config =
        serde_json::from_value(raw["rc"].clone()).map_err(|e| e.to_string())?;
    config.fill = fill;
    let corners = raw["corners"]
        .as_array()
        .filter(|a| (1..=16).contains(&a.len()))
        .ok_or("Expected 1-16 corners")?;
    let mut reports = Vec::<Value>::new();
    let mut spef = Value::Null;
    for c in corners {
        let mut r = run(
            synth,
            build,
            &serde_json::to_vec(c).map_err(|e| e.to_string())?,
            sdc,
            Some(Parasitics::Route(&config)),
            endpoints_for_eco,
            goals,
        )?;
        let text = r["spef"].take();
        if !spef.is_null() && spef != text {
            return Err("Incompatible SPEF across corners".into());
        }
        spef = text;
        if reports.iter().any(|q| q["corner"] == r["corner"]) {
            return Err("Duplicate timing corner".into());
        }
        r.as_object_mut().unwrap().remove("spef");
        reports.push(r);
    }
    let mut out = combine(reports, library);
    out["spef"] = spef;
    Ok(out)
}

/// Recompute timing with an explicit, complete SPEF for every named NLDM
/// corner. Caller owns the extraction receipt and layout provenance check.
/// No geometry-derived RC or wire capacitance is substituted for missing data.
pub fn analyze_spef(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    by_corner: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<Value> {
    spef(synth, build, library, sdc, by_corner, None)
}

pub(super) fn spef(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    by_corner: &Map<Vec<u8>>,
    goals: Option<mcmm::Targets>,
) -> Result<Value> {
    if library.len() > 32 << 20 || !(1..=16).contains(&by_corner.len()) {
        return Err("Expected a timing bundle and 1-16 SPEF corners".into());
    }
    let raw: Value = serde_json::from_slice(library).map_err(|e| e.to_string())?;
    let corners = raw["corners"]
        .as_array()
        .filter(|a| raw["schema"] == "siliconforge.sta-corners.v1" && a.len() == by_corner.len())
        .ok_or("SPEF corner count must match the NLDM bundle")?;
    let mut seen = BTreeSet::new();
    let mut hashes = BTreeSet::new();
    let mut networks = BTreeSet::new();
    let mut reports = Vec::new();
    let mut reasons = BTreeSet::new();
    for c in corners {
        let key = c["corner"]
            .as_str()
            .filter(|k| !k.trim().is_empty())
            .ok_or("Missing corner name")?;
        if !seen.insert(key) {
            return Err("Duplicate timing corner".into());
        }
        let bytes = by_corner
            .get(key)
            .ok_or_else(|| format!("No SPEF for {key}"))?;
        let report = run(
            synth,
            build,
            &serde_json::to_vec(c).map_err(|e| e.to_string())?,
            sdc,
            Some(Parasitics::Spef(bytes)),
            false,
            goals,
        )
        .map_err(|e| format!("{key}: {e}"))?;
        let rc = &report["parasitics"];
        hashes.insert(
            rc["spef_sha256"]
                .as_str()
                .ok_or("Missing source digest")?
                .to_owned(),
        );
        if !networks.insert(
            rc["network_sha256"]
                .as_str()
                .ok_or("Missing network digest")?
                .to_owned(),
        ) {
            reasons.insert("REUSED_RC_NETWORK");
        }
        if rc["unverified_producer"] == true {
            reasons.insert("UNVERIFIED_PRODUCER");
        }
        if report["synthetic"] == true {
            reasons.insert("SYNTHETIC_LIBRARY");
        }
        if rc["internal_export"] == true {
            reasons.insert("INTERNAL_SPEF_REPLAY");
        }
        if rc["coupling_pairs"] != 0 {
            reasons.insert("GROUNDED_COUPLING_APPROXIMATION");
        }
        reports.push(report);
    }
    let mut out = combine(reports, library);
    let rc = &out["parasitics"];
    out["parasitics"] = json!({
        "model":"spef-tree-elmore", "nets":rc["nets"],"terminals":rc["terminals"],
        "coverage_pct":100,"distinct_spef":hashes.len(),"distinct_networks":networks.len()
    });
    out["timing_status"] = out["status"].clone();
    out["review_reasons"] = json!(reasons);
    // The aggregate does not have a single load or a single wire capacitance.
    out["wire_ff_per_um"] = Value::Null;
    out["longest_net"]["load_ff"] = Value::Null;
    for r in out["corners"].as_array_mut().unwrap() {
        r["timing_status"] = r["status"].clone();
        if !reasons.is_empty() {
            r["status"] = json!("INCONCLUSIVE");
        }
    }
    if !reasons.is_empty() {
        out["status"] = json!("INCONCLUSIVE");
    }
    Ok(out)
}

fn combine(reports: Vec<Value>, library: &[u8]) -> Value {
    let mut out = reports[0].clone();
    for mode in ["setup", "hold"] {
        let r = reports
            .iter()
            .min_by(|a, b| {
                a[mode]["wns_ns"]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&b[mode]["wns_ns"].as_f64().unwrap())
            })
            .unwrap();
        out[mode] = r[mode].clone();
        out[mode]["corner"] = r["corner"].clone();
    }
    out["clock_tree"] = reports
        .iter()
        .max_by(|a, b| {
            a["clock_tree"]["skew_ns"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["clock_tree"]["skew_ns"].as_f64().unwrap())
        })
        .unwrap()["clock_tree"]
        .clone();
    for key in ["lookups", "clamped_lookups"] {
        out[key] = json!(
            reports
                .iter()
                .map(|r| r[key].as_u64().unwrap())
                .sum::<u64>()
        );
    }
    for (field, count) in [
        ("slow_pins_ps", "max_slew_violations"),
        ("overloaded_pins_ff", "max_cap_violations"),
    ] {
        let mut pins = Map::<Value>::new();
        for r in &reports {
            for (name, val) in r[field].as_object().unwrap() {
                let ratio = |v: &Value| v["value"].as_f64().unwrap() / v["limit"].as_f64().unwrap();
                if pins.get(name).is_none_or(|v| ratio(v) < ratio(val)) {
                    let mut v = val.clone();
                    v["corner"] = r["corner"].clone();
                    pins.insert(name.clone(), v);
                }
            }
        }
        out[field] = json!(pins);
        out[count] = json!(pins.len());
    }
    out["synthetic"] = json!(reports.iter().any(|r| r["synthetic"] == true));
    out["status"] = json!(if reports.iter().any(|r| r["status"] == "INCONCLUSIVE") {
        "INCONCLUSIVE"
    } else if reports.iter().any(|r| r["status"] == "FAIL") {
        "FAIL"
    } else {
        "PASS"
    });
    out["library_sha256"] = json!(digest(library));
    out["corner"] = json!("multi");
    out["clamp_details"] = Value::Array(
        reports
            .iter()
            .flat_map(|r| {
                r["clamp_details"].as_array().unwrap().iter().map(|v| {
                    let mut detail = v.clone();
                    detail["corner"] = r["corner"].clone();
                    detail
                })
            })
            .collect(),
    );
    out["input_loads"] = reports
        .iter()
        .find(|r| r["corner"] == out["setup"]["corner"])
        .unwrap()["input_loads"]
        .clone();
    for f in ["nominal_v", "nominal_c", "source_sha256"] {
        out[f] = Value::Null;
    }
    out["corners"] = Value::Array(reports);
    out
}
