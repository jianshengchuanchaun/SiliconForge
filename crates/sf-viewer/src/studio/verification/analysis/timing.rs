//! Recheck the fixed local sidecars on a worker thread. The plan may contain
//! paths on another machine: never follow them from the verification manager.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const BAD: &str = "SPEF 回标文件、版本或结论不一致";

fn read_json(dir: &Path, name: &str, limit: u64, pin: &Value) -> Result<Value, String> {
    let bytes = records::bytes(&dir.join(name), limit)?;
    if !hex(pin) || *pin != digest(&bytes) {
        return Err(format!("回标文件摘要不符 · {name}"));
    }
    serde_json::from_slice(&bytes).map_err(|_| format!("回标文件损坏 · {name}"))
}

fn items(v: &Value) -> Result<&Vec<Value>, String> {
    v.as_array().ok_or_else(|| BAD.into())
}

fn equal(a: &Value, b: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|k| !a[*k].is_null() && a[*k] == b[*k])
}

fn sources<'a>(
    m: &'a Value,
    p: &Value,
    external: bool,
) -> Result<BTreeMap<&'a str, &'a Value>, String> {
    let src = items(&m["sources"])?;
    let plans = items(&p["corners"])?;
    if p["schema"] != "siliconforge.spef-plan.v1"
        || p["mode"] != if external { "external" } else { "replay" }
        || !equal(
            p,
            &m["binding"],
            &["verify_head", "checked_sha256", "source_sha256"],
        )
        || src.len() != plans.len()
        || !(1..=16).contains(&src.len())
        || m["corners"] != src.len()
    {
        return Err(BAD.into());
    }
    let mut map = BTreeMap::new();
    let mut inventories = BTreeSet::new();
    for (s, entry) in src.iter().zip(plans) {
        let k = label(&s["corner"])?;
        if entry["corner"] != k
            || map.insert(k, s).is_some()
            || !hex(&s["spef_sha256"])
            || entry["spef"]["file"].as_str().is_none_or(str::is_empty)
            || entry["spef"]["sha256"] != s["spef_sha256"]
            || entry["rc_corner"] != s["rc_corner"]
            || (external
                && (label(&s["rc_corner"]).is_err()
                    || !hex(&s["inventory_sha256"])
                    || entry["inventory"]["file"]
                        .as_str()
                        .is_none_or(str::is_empty)
                    || (m["status"] != "INCONCLUSIVE"
                        && !inventories.insert(label(&s["inventory_sha256"])?))
                    || entry["inventory"]["sha256"] != s["inventory_sha256"]))
            || (!external
                && (!entry["inventory"].is_null()
                    || !s["inventory_sha256"].is_null()
                    || !s["rc_corner"].is_null()))
        {
            return Err(BAD.into());
        }
    }
    Ok(map)
}

// Recompute the classification from the reported corner data. A replay can
// have clean numeric margins but its display status always stays inconclusive.
fn numerical(t: &Value, baseline: &Value) -> Result<&'static str, String> {
    if t["schema"] != "siliconforge.sta.v1"
        || t["release_allowed"] != false
        || t["estimated"] != true
        || t["sta_backannotated"] != true
        || !equal(t, baseline, &["period_ns", "synthetic"])
        || t["timed_nets"] != baseline["parasitics"]["nets"]
    {
        return Err(BAD.into());
    }
    let mut fail = false;
    for check in ["setup", "hold"] {
        let a = &t[check];
        let n = count(&a["endpoints"])?;
        let violations = count(&a["violations"])?;
        let slack = a["wns_ns"].as_f64().ok_or(BAD)?;
        let tns = a["tns_ns"].as_f64().ok_or(BAD)?;
        let arrival = a["arrival_ns"].as_f64().ok_or(BAD)?;
        let required = a["required_ns"].as_f64().ok_or(BAD)?;
        let delta = if check == "setup" {
            required - arrival
        } else {
            arrival - required
        };
        let tolerance = 16. * f64::EPSILON * arrival.abs().max(required.abs()).max(1.);
        if n == 0
            || (slack - delta).abs() > tolerance
            || violations > n
            || a["endpoints"] != baseline[check]["endpoints"]
            || (slack < 0.) != (violations > 0)
            || (violations == 0 && tns != 0.)
            || (violations > 0 && tns > slack)
            || violations != items(&a["violating_endpoints"])?.len() as u64
        {
            return Err(BAD.into());
        }
        fail |= violations != 0;
    }
    let clamped = count(&t["clamped_lookups"])?;
    let mut limited = clamped > 0;
    if limited == items(&t["clamp_details"])?.is_empty() {
        return Err(BAD.into());
    }
    for (key, detail) in [
        ("max_cap_violations", "overloaded_pins_ff"),
        ("max_slew_violations", "slow_pins_ps"),
    ] {
        let n = count(&t[key])?;
        if n != t[detail].as_object().ok_or(BAD)?.len() as u64 {
            return Err(BAD.into());
        }
        limited |= n > 0;
    }
    let result = if limited {
        "INCONCLUSIVE"
    } else if fail {
        "FAIL"
    } else {
        "PASS"
    };
    if t["timing_status"] != result {
        return Err(BAD.into());
    }
    Ok(result)
}

fn verify_reports(
    m: &Value,
    h: &Heads,
    p: &Value,
    t: &Value,
    external: bool,
) -> Result<(), String> {
    let mut inputs = sources(m, p, external)?;
    let corners = items(&t["corners"])?;
    let baseline = &h.timing;
    let original = items(&baseline["corners"])?;
    let strict = m["status"] != "INCONCLUSIVE";
    if !equal(
        m,
        t,
        &[
            "binding",
            "top",
            "review_reasons",
            "status",
            "timing_status",
        ],
    ) || !equal(
        t,
        &m["binding"],
        &["mapped_sha256", "library_sha256", "sdc_sha256"],
    ) || !equal(
        &t["parasitics"],
        m,
        &["nets", "terminals", "coverage_pct", "distinct_networks"],
    ) || t["parasitics"]["model"] != "spef-tree-elmore"
        || t["timed_nets"] != m["nets"]
        || t["instances"] != h.stream["summary"]["active_count"]
        || corners.len() != inputs.len()
        || original.len() != inputs.len()
        || (strict && t["synthetic"] != false)
    {
        return Err(BAD.into());
    }
    let aggregate = numerical(t, baseline)?;
    let mut spefs = BTreeSet::new();
    let mut networks = BTreeSet::new();
    let mut failed = false;
    let mut limited = false;
    for (c, reference) in corners.iter().zip(original) {
        let name = label(&c["corner"])?;
        let source = inputs.remove(name).ok_or(BAD)?;
        let rc = &c["parasitics"];
        let numerical = numerical(c, baseline)?;
        failed |= numerical == "FAIL";
        limited |= numerical == "INCONCLUSIVE";
        if c["corner"] != reference["corner"]
            || !hex(&c["library_sha256"])
            || (strict
                && (!equal(c, reference, &["nominal_v", "nominal_c"])
                    || !c["source_sha256"].as_str().is_some_and(|s| {
                        s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                    })))
            || !equal(
                c,
                t,
                &[
                    "top",
                    "mapped_sha256",
                    "sdc_sha256",
                    "instances",
                    "timed_nets",
                ],
            )
            || !equal(rc, m, &["coverage_pct", "nets", "terminals"])
            || rc["model"] != "spef-tree-elmore"
            || rc["spef_sha256"] != source["spef_sha256"]
            || !hex(&rc["network_sha256"])
            || count(&rc["timed_sinks"])?.checked_add(count(&m["nets"])?)
                != Some(count(&m["terminals"])?)
            || count(&rc["sections"])?.checked_add(count(&m["nets"])?) != Some(count(&rc["nodes"])?)
            || (external && rc["internal_export"] != false)
            || (strict
                && (rc["unverified_producer"] != false
                    || rc["coupling_pairs"] != 0
                    || c["status"] != numerical))
        {
            return Err(BAD.into());
        }
        spefs.insert(label(&rc["spef_sha256"])?);
        networks.insert(label(&rc["network_sha256"])?);
    }
    if t["parasitics"]["distinct_spef"] != spefs.len()
        || m["distinct_networks"] != networks.len()
        || strict && (networks.len() != corners.len() || spefs.len() != corners.len())
        || aggregate
            != if limited {
                "INCONCLUSIVE"
            } else if failed {
                "FAIL"
            } else {
                "PASS"
            }
    {
        return Err(BAD.into());
    }
    for (key, field) in [("setup", "setup_ns"), ("hold", "hold_ns")] {
        let worst = corners
            .iter()
            .min_by(|a, b| {
                a[key]["wns_ns"]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&b[key]["wns_ns"].as_f64().unwrap())
            })
            .ok_or(BAD)?;
        if t[key]["corner"] != worst["corner"]
            || !equal(&t[key], &worst[key], &["wns_ns", "violations", "endpoints"])
            || t[key]["wns_ns"] != m[field]
        {
            return Err(BAD.into());
        }
    }
    Ok(())
}

pub(super) fn review(m: &Value, h: &Heads, dir: &Path) -> Result<(String, String, bool), String> {
    let (head, gds) = h.verify.as_ref().ok_or("缺少受检版图记录")?;
    let b = &m["binding"];
    let external = m["external"].as_bool().ok_or(BAD)?;
    let reasons = items(&m["review_reasons"])?;
    let status = label(&m["status"])?;
    let n = count(&m["nets"])?;
    let corners = count(&m["corners"])?;
    let clean = ["drc", "erc"]
        .iter()
        .all(|k| h.checks[k] == "PASS" && h.checks[format!("{k}_count")] == 0);
    let definitive = status != "INCONCLUSIVE";
    if b["verify_head"] != *head
        || &b["checked_sha256"] != gds
        || h.checks["lvs"] != "PASS"
        || h.checks["lvs_count"] != 0
        || !equal(
            b,
            &h.checks,
            &["run_id", "source_sha256", "stack", "stack_confirmed"],
        )
        || !equal(b, &h.stream, &["layout_sha256", "project_sha256"])
        || !equal(b, &h.stream["summary"], &["top", "mapped_sha256"])
        || !equal(
            b,
            &h.timing["binding"],
            &[
                "stream_head",
                "layout_sha256",
                "project_sha256",
                "mapped_sha256",
                "sdc_sha256",
                "library_sha256",
            ],
        )
        || b["library_sha256"] != h.lib
        || b["profile_sha256"] != m["files"]["plan.json"]
        || m["estimated"] != true
        || m["sta_backannotated"] != true
        || m["human_approval"] != "PENDING"
        || m["coverage_pct"] != 100
        || n == 0
        || count(&m["terminals"])? <= n
        || b["stage"]
            != if external {
                "external_spef"
            } else {
                "spef_replay"
            }
        || reasons.iter().any(|r| r == "LOCAL_REPLAY") == external
        || !matches!(status, "INCONCLUSIVE" | "PASS" | "FAIL")
        || (definitive
            && (!external
                || !clean
                || !reasons.is_empty()
                || b["stack_confirmed"] != true
                || m["timing_status"] != status))
    {
        return Err(BAD.into());
    }
    let plan = read_json(dir, "plan.json", 1, &m["files"]["plan.json"])?;
    let t = read_json(dir, "timing.json", 16, &m["files"]["timing.json"])?;
    verify_reports(m, h, &plan, &t, external)?;
    let setup = m["setup_ns"].as_f64().ok_or(BAD)?;
    let hold = m["hold_ns"].as_f64().ok_or(BAD)? * 1000.;
    if !hold.is_finite() {
        return Err(BAD.into());
    }
    let mode = if external { "外部" } else { "回放" };
    let summary = if definitive { status } else { "待复核" };
    Ok((
        format!("{mode} · {summary}"),
        format!(
            "{corners} 个工况 · {n} 个网 · 建立 {setup:+.3} ns · 保持 {hold:+.2} ps · 独立估算"
        ),
        status != "PASS",
    ))
}
