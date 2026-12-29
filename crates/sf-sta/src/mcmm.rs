//! Multi-mode, multi-corner analysis. The original SDC is always run verbatim.
//! The diagnostic mode tightens the period in memory and re-runs full STA.
//! A real second SDC may be supplied instead through the paired entry points.
use super::{Design, Map, Result, Value, WireCaps, digest, json, multi, sdc};
use serde::Deserialize;
use std::collections::BTreeSet;

const STRESS_NS: f64 = 0.050;
const LIMITS: [&str; 3] = [
    "clamped_lookups",
    "max_cap_violations",
    "max_slew_violations",
];

#[derive(Clone, Copy, Debug)]
pub struct Targets {
    pub hold_ps: f64,
    pub setup_ns: f64,
}

impl Targets {
    pub fn validate(self) -> Result<()> {
        if !self.hold_ps.is_finite()
            || !self.setup_ns.is_finite()
            || self.hold_ps < 0.0
            || self.setup_ns < 0.0
        {
            return Err("Expected finite, non-negative hold and setup targets".into());
        }
        Ok(())
    }
}

/// A generated constraint stress, not a claim of scan or test-vector coverage.
/// Only replace the number in the supported create_clock statement. Both SDCs
/// are independently parsed by the STA engine before accepting the matrix.
fn stress(sdc: &str) -> Result<String> {
    if sdc.len() > 1 << 20 {
        return Err("Oversized constraints".into());
    }
    let mut at = None;
    let mut i = 0;
    for line in sdc.split_inclusive('\n') {
        let cmd = line.split(['[', '#']).next().unwrap();
        let words: Vec<_> = cmd.split_whitespace().collect();
        if let ["create_clock", "-name", "core", "-period", value] = words.as_slice() {
            let pos = i + cmd.trim_end().len() - value.len();
            if at.replace((pos, *value)).is_some() {
                return Err("Multiple clock definitions".into());
            }
        }
        i += line.len();
    }
    let (pos, value) = at.ok_or("No supported functional clock")?;
    let period = value
        .parse::<f64>()
        .map_err(|_| "Invalid functional period")?
        - STRESS_NS;
    if !period.is_finite() || period <= 0.0 {
        return Err("Functional period must exceed 50 ps for clock stress".into());
    }
    let mut new = sdc.to_owned();
    new.replace_range(pos..pos + value.len(), &period.to_string());
    Ok(new)
}

/// Returns the unmodified, full functional STA result followed by the MCMM
/// matrix. Identical fill maps in both runs represent one nominal RC model.
pub fn analyze_after_fill(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    fill: WireCaps,
    target: Targets,
) -> Result<(Value, Value)> {
    let second = stress(sdc)?;
    paired([sdc, &second], true, target, |mode| {
        multi::bundle(
            synth,
            build,
            library,
            mode,
            Some(fill.clone()),
            false,
            Some(target),
        )
    })
}

/// One pinned SPEF per PVT name. Invalid/missing SPEF inputs do not fall back
/// to route estimates. Independent physical provenance is the caller's duty.
pub fn analyze_spef(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    by_corner: &Map<Vec<u8>>,
    target: Targets,
) -> Result<(Value, Value)> {
    let second = stress(sdc)?;
    paired([sdc, &second], true, target, |mode| {
        multi::spef(synth, build, library, mode, by_corner, Some(target))
    })
}

fn require_changed_mode(synth: &Value, sdcs: [&str; 2]) -> Result<()> {
    if sdcs.iter().any(|s| s.len() > 1 << 20) {
        return Err("Oversized constraints".into());
    }
    let design = Design::deserialize(synth).map_err(|_| "Invalid design")?;
    let parse = |s| sdc::parse(&design, s, design.clock.as_deref());
    if parse(sdcs[0])? == parse(sdcs[1])? {
        return Err("Both SDCs specify the same mode".into());
    }
    Ok(())
}

/// Two explicit, distinct SDC modes on the same post-fill geometry.
pub fn paired_after_fill(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdcs: [&str; 2],
    fill: &WireCaps,
    target: Targets,
) -> Result<(Value, Value)> {
    require_changed_mode(synth, sdcs)?;
    paired(sdcs, false, target, |mode| {
        multi::bundle(
            synth,
            build,
            library,
            mode,
            Some(fill.clone()),
            false,
            Some(target),
        )
    })
}

/// Two explicit SDC modes on the same external SPEF corner assignments.
pub fn paired_spef(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdcs: [&str; 2],
    by_corner: &Map<Vec<u8>>,
    target: Targets,
) -> Result<(Value, Value)> {
    require_changed_mode(synth, sdcs)?;
    paired(sdcs, false, target, |mode| {
        multi::spef(synth, build, library, mode, by_corner, Some(target))
    })
}

fn number(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|x| x.is_finite())
        .ok_or_else(|| "Expected a finite STA value".into())
}

fn paired(
    sdcs: [&str; 2],
    generated: bool,
    target: Targets,
    run: impl Fn(&str) -> Result<Value>,
) -> Result<(Value, Value)> {
    target.validate()?;
    if sdcs[0] == sdcs[1] {
        return Err("Two distinct SDC modes required".into());
    }
    let mut first = run(sdcs[0])?;
    let mut second = run(sdcs[1])?;
    second
        .as_object_mut()
        .ok_or("Missing alternate results")?
        .remove("spef");
    let reports = [&first, &second];
    let names = ["functional", if generated { "stress" } else { "alternate" }];
    if generated
        && (number(&first["period_ns"])? - number(&second["period_ns"])? - STRESS_NS).abs() > 1e-9
    {
        return Err("Clock stress was not applied".into());
    }
    let corners = first["corners"]
        .as_array()
        .filter(|v| v.len() >= 2)
        .ok_or("MCMM needs at least two characterized corners")?;
    let mut rows = Vec::new();
    let mut limits = [0u64; 3];
    let mut reasons = BTreeSet::new();
    let mut networks = BTreeSet::new();
    let mut matrix = json!({"schema":"siliconforge.mcmm.v1","estimated":true,
        "top":first["top"],"mapped_sha256":first["mapped_sha256"],"library_sha256":first["library_sha256"],
        "mode_count":2,"corner_count":corners.len(),"generated_stress":generated,
        "scope":if generated {"functional_and_period_stress"} else {"two_supplied_sdcs"},
        "target":{"hold_ps":target.hold_ps,"setup_ns":target.setup_ns},
        "limitations":first["limitations"],"release_allowed":false,"signoff":false,
        "human_approval":"PENDING","synthetic":first["synthetic"]});
    let mut met = true;
    let mut pass = true;
    let mut worst = [f64::INFINITY; 2];
    for (i, report) in reports.iter().enumerate() {
        let mode = names[i];
        let source = digest(sdcs[i].as_bytes());
        let entries = report["corners"]
            .as_array()
            .filter(|v| v.len() == corners.len())
            .ok_or("Mismatched MCMM corner coverage")?;
        if report["sdc_sha256"] != source || report["library_sha256"] != first["library_sha256"] {
            return Err("MCMM constraint or library mismatch".into());
        }
        if let Some(items) = report["review_reasons"].as_array() {
            for item in items {
                reasons.insert(item.as_str().ok_or("Invalid SPEF review reason")?);
            }
        }
        if report["synthetic"] != false {
            reasons.insert("SYNTHETIC_LIBRARY");
        }
        if report["status"] == "INCONCLUSIVE" {
            reasons.insert("STA_INCONCLUSIVE");
        }
        let mut minima = [f64::INFINITY; 2];
        let mut seen = BTreeSet::new();
        for (c, orig) in entries.iter().zip(corners) {
            let name = c["corner"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("Missing corner name")?;
            let spef = c["parasitics"]["spef_sha256"]
                .as_str()
                .ok_or("Missing SPEF digest")?;
            if !seen.insert(name)
                || c["sdc_sha256"] != source
                || c["period_ns"] != report["period_ns"]
                || c["parasitics"]["spef_sha256"] != orig["parasitics"]["spef_sha256"]
                || c["estimated"] != true
                || c["release_allowed"] != false
                || [
                    "top",
                    "clock",
                    "mapped_sha256",
                    "instances",
                    "timed_nets",
                    "corner",
                    "library_sha256",
                ]
                .iter()
                .any(|k| c[*k].is_null() || c[*k] != orig[*k])
            {
                return Err("MCMM corner, design or RC mismatch".into());
            }
            networks.insert(c["parasitics"]["network_sha256"].as_str().unwrap_or(spef));
            let mut row = json!({"mode":mode,"period_ns":c["period_ns"],"sdc_sha256":source,
                "corner":name,"nominal_v":c["nominal_v"],"nominal_c":c["nominal_c"],
                "spef_sha256":spef,"network_sha256":c["parasitics"]["network_sha256"],
                "rc_model":c["parasitics"]["model"],"status":c["status"],"endpoints":c["hold"]["endpoints"],
                "clock_skew_ns":c["clock_tree"]["skew_ns"]});
            let mut ok = c["status"] == "PASS";
            for (j, key) in LIMITS.iter().enumerate() {
                let n = c[*key].as_u64().ok_or("Missing STA limits")?;
                limits[j] = limits[j].max(n);
                row[*key] = n.into();
                if n > 0 {
                    reasons.insert("ELECTRICAL_OR_TABLE_LIMIT");
                    ok = false;
                }
            }
            for (j, (key, field, scale)) in [("hold", "hold_ps", 1000.), ("setup", "setup_ns", 1.)]
                .iter()
                .enumerate()
            {
                let path = &c[*key];
                let val = number(&path["wns_ns"])? * scale;
                let endpoints = path["endpoints"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .ok_or("Empty STA coverage")?;
                if corners[0][*key]["endpoints"] != endpoints
                    || path["endpoint"].as_str().is_none_or(str::is_empty)
                    || path["critical_path"].as_array().is_none_or(Vec::is_empty)
                {
                    return Err("Incomplete MCMM endpoint or path coverage".into());
                }
                let below = path["below_target"]
                    .as_u64()
                    .filter(|n| *n <= endpoints)
                    .ok_or("Missing MCMM deficit count")?;
                let threshold = if j == 0 {
                    target.hold_ps
                } else {
                    target.setup_ns
                };
                if (below > 0) != (val < threshold) {
                    return Err("Inconsistent MCMM deficit count".into());
                }
                row[format!("{key}_below_target")] = below.into();
                ok &= path["violations"] == 0 && val >= 0.;
                row[*field] = val.into();
                row[format!("{key}_endpoint")] = path["endpoint"].clone();
                row[format!("{key}_violations")] = path["violations"].clone();
                minima[j] = minima[j].min(val);
                if val < worst[j] {
                    worst[j] = val;
                    let mut detail = path.clone();
                    detail["mode"] = mode.into();
                    detail["corner"] = c["corner"].clone();
                    detail["spef_sha256"] = spef.into();
                    matrix[format!("worst_{key}")] = detail;
                }
            }
            let hit = ok
                && number(&row["hold_ps"])? >= target.hold_ps
                && number(&row["setup_ns"])? >= target.setup_ns;
            row["target_met"] = hit.into();
            pass &= ok;
            met &= hit;
            rows.push(row);
        }
        if minima[0] != 1000. * number(&report["hold"]["wns_ns"])?
            || minima[1] != number(&report["setup"]["wns_ns"])?
        {
            return Err("Per-corner and aggregate WNS differ".into());
        }
        matrix[mode] = json!({"period_ns":report["period_ns"],"sdc_sha256":source,
            "status":report["status"],"hold_ps":minima[0],"setup_ns":minima[1],
            "setup_uncertainty_ns":report["setup"]["uncertainty_ns"],"hold_uncertainty_ns":report["hold"]["uncertainty_ns"],
            "hold_corner":report["hold"]["corner"],"setup_corner":report["setup"]["corner"]});
    }
    for (k, n) in LIMITS.into_iter().zip(limits) {
        matrix["limits"][k] = n.into();
    }
    let inconclusive = !reasons.is_empty();
    met &= !inconclusive;
    matrix["target_met"] = met.into();
    matrix["status"] = json!(if inconclusive {
        "INCONCLUSIVE"
    } else if met {
        "TARGET_MET"
    } else {
        "BELOW_TARGET"
    });
    matrix["sta"] = json!(if inconclusive {
        "INCONCLUSIVE"
    } else if pass {
        "PASS"
    } else {
        "FAIL"
    });
    matrix["hold_ps"] = worst[0].into();
    matrix["setup_ns"] = worst[1].into();
    matrix["hold_margin_ps"] = (worst[0] - target.hold_ps).into();
    matrix["setup_margin_ns"] = (worst[1] - target.setup_ns).into();
    matrix["distinct_rc_networks"] = networks.len().into();
    matrix["scenario_count"] = rows.len().into();
    matrix["scenarios"] = rows.into();
    matrix["review_reasons"] = json!(reasons);
    // Preserve the exact legacy functional report and its artifact hashes.
    for check in ["hold", "setup"] {
        first[check]
            .as_object_mut()
            .ok_or("Missing timing data")?
            .remove("below_target");
        for c in first["corners"].as_array_mut().ok_or("Missing corners")? {
            c[check]
                .as_object_mut()
                .ok_or("Missing check")?
                .remove("below_target");
        }
    }
    Ok((first, matrix))
}
