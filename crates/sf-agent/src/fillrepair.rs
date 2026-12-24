//! Pre-fill screening driven by post-fill electrical violations. The output
//! proposes an isolated project for a new physical run. A routed candidate
//! cannot establish the status of its future filled layout.
use super::*;
use crate::closure::{materialize, metrics, score};
use std::collections::{BTreeMap, BTreeSet};

mod drive;
mod sensitivity;

const MAX_TARGETS: usize = 512;
const CHECKS: [&str; 3] = ["drc", "lvs", "erc"];

fn matches_corners(a: &Value, b: &Value) -> bool {
    let (Some(old), Some(new)) = (a["corners"].as_array(), b["corners"].as_array()) else {
        return false;
    };
    !old.is_empty()
        && old.len() == new.len()
        && a["top"].is_string()
        && a["top"] == b["top"]
        && a["period_ns"].is_number()
        && a["period_ns"] == b["period_ns"]
        && a["synthetic"] == b["synthetic"]
        && old.iter().zip(new).all(|(x, y)| {
            [
                "corner",
                "sdc_sha256",
                "library_sha256",
                "period_ns",
                "synthetic",
            ]
            .iter()
            .all(|k| !x[*k].is_null() && x[*k] == y[*k])
                && ["setup", "hold"].iter().all(|k| {
                    x[*k]["endpoints"].as_u64().is_some_and(|n| n > 0)
                        && x[*k]["endpoints"] == y[*k]["endpoints"]
                })
        })
}

fn check_inputs(db: &Database, s: &Value, pre: &Value, t: &Value, pex: &Value) -> Result<()> {
    let r = db.current();
    let v = &r.data["verification"];
    let binding = &t["binding"];
    if pex["schema"] != "siliconforge.postfill-pex.v1"
        || t["schema"] != "siliconforge.sta.v1"
        || t["release_allowed"] != false
        || t["estimated"] != true
        || pex["release_allowed"] != false
        || pex["estimated"] != true
        || pex["top"] != s["top"]
        || t["top"] != s["top"]
        || binding["stage"] != "post_fill_estimate"
        || pre["binding"]["stage"] != "pre_fill_routing"
        || !CHECKS.iter().all(|k| v[*k] == "PASS")
        || binding["verify_head"] != r.head
        || binding["run_id"] != v["run_id"]
        || binding["checked_sha256"] != r.data["checked_sha256"]
        || binding["layout_sha256"] != r.data["layout_sha256"]
        || binding["layout_sha256"] == binding["checked_sha256"]
        || binding["stream_head"] != db.history()[4].head
        || binding["project_sha256"] != r.data["project_sha256"]
        || binding["mapped_sha256"] != s["mapped_sha256"]
        || t["mapped_sha256"] != s["mapped_sha256"]
        || binding["checked_sha256"] != pex["checked_sha256"]
        || binding["layout_sha256"] != pex["base_layout_sha256"]
        || binding["fill_sha256"] != pex["fill_report_sha256"]
        || !binding["fill_sha256"].is_string()
        || t["sdc_sha256"] != binding["sdc_sha256"]
        || t["library_sha256"] != binding["library_sha256"]
        || [
            "mapped_sha256",
            "layout_sha256",
            "project_sha256",
            "library_sha256",
            "sdc_sha256",
            "stream_head",
        ]
        .iter()
        .any(|k| !binding[*k].is_string() || binding[*k] != pre["binding"][*k])
        || !matches_corners(pre, t)
        || !feedback::safe_timing(t, t)
    {
        return Err("Expected matching post-fill STA, geometry and clean physical evidence".into());
    }
    Ok(())
}

// Include nearby loads of the same physical master. Small routing changes
// can otherwise move a sibling over the limit during the very next refill.
// Use base wire capacitance rather than total load to avoid double-counting
// pin capacitance and ranking dense fill fragments as intrinsic wire load.
fn targets(s: &Value, map: &Value, t: &Value, pex: &Value) -> Result<Vec<BTreeSet<String>>> {
    let ranked = feedback::rank(s, map, t)?;
    if ranked.is_empty() {
        return Ok(vec![]);
    }
    let eligible = feedback::eligible(s, map)?;
    let mut drivers = BTreeMap::new();
    for gate in s["instances"].as_array().ok_or("Missing gates")? {
        let kind = gate["kind"].as_str().ok_or("Missing gate kind")?;
        let pin = map["cells"][kind]["pins"][if kind == "DFF" { "Q" } else { "Y" }]
            .as_str()
            .ok_or("Missing driver pin")?;
        let wire = gate["pins"][pin].as_str().ok_or("Missing driven net")?;
        if eligible.contains(wire) {
            let master = gate["master"].as_str().ok_or("Missing driver master")?;
            let cap = pex["nets"][wire]["base_cap_ff"]
                .as_f64()
                .filter(|v| v.is_finite() && *v > 0.)
                .ok_or("Missing or invalid route capacitance")?;
            if drivers.insert(wire, (master, cap)).is_some() {
                return Err("Multiple internal drivers".into());
            }
        }
    }
    let needed: BTreeSet<String> = ranked
        .iter()
        .take(MAX_TARGETS)
        .map(|(net, _)| net.clone())
        .collect();
    let mut thresholds = BTreeMap::<&str, f64>::new();
    for net in &needed {
        let &(master, cap) = drivers.get(net.as_str()).ok_or("Unbound overloaded net")?;
        let floor = thresholds.entry(master).or_insert(cap);
        *floor = floor.min(cap);
    }
    let mut nearby: Vec<_> = drivers
        .into_iter()
        .filter_map(|(wire, (master, cap))| {
            if needed.contains(wire) {
                None
            } else {
                thresholds.get(master).map(|floor| (wire, cap / floor))
            }
        })
        .collect();
    nearby.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    let mut sets = vec![];
    for fraction in [0.90, f64::INFINITY, 0.80, 1.0] {
        let mut names = needed.clone();
        for &(net, ratio) in &nearby {
            if names.len() >= MAX_TARGETS || ratio < fraction {
                break;
            }
            names.insert(net.to_owned());
        }
        if !sets.contains(&names) {
            sets.push(names);
        }
    }
    Ok(sets)
}

fn set_rows(recipe: &mut Value, heights: &[usize], minimum: usize) {
    recipe["rows"] = heights.iter().sum::<usize>().into();
    recipe["panel_rows"] = minimum.into();
    recipe["panel_heights"] = json!(heights);
}

pub(super) fn fit_rows(
    db: &Database,
    out: &Path,
    p: &Value,
    tech: &Value,
    recipe: &mut Value,
    i: usize,
    refine: bool,
) -> Result<()> {
    let Some(minimum) = tech["panel_rows"].as_u64().map(|x| x as usize) else {
        return Ok(());
    };
    if !(4..=1024).contains(&minimum) || !minimum.is_multiple_of(2) {
        return Ok(());
    }
    let rows = tech["rows"].as_u64().ok_or("Missing row budget")? as usize;
    let count = tech["panel_heights"]
        .as_array()
        .filter(|h| !h.is_empty())
        .map_or(rows / minimum, Vec::len);
    if !(1..=128).contains(&count) {
        return Err("Invalid panel count".into());
    }
    let pilot_height = (1024 / count).min(16);
    let mut pilot = recipe.clone();
    // The first search starts from a uniform allocation. For a follow-up
    // sizing delta, seed demand estimation with the verified panel profile.
    // Otherwise a transient pilot bottleneck can permanently grow a panel.
    if !refine || tech["panel_heights"].as_array().is_none_or(Vec::is_empty) {
        pilot["rows"] = json!(count * pilot_height);
        pilot["panel_rows"] = json!(pilot_height);
        pilot["panel_heights"] = Value::Null;
    }
    let mut heights = Vec::new();
    // Re-legalizing at the estimated height can change the required tracks.
    // Grow only panels where the recalculated demand no longer fits.
    for pass in 0..4 {
        let path = materialize(
            db,
            &out.join(format!("estimate-{i}-{pass}")),
            p,
            tech,
            &pilot,
        )?;
        let Ok(next) = sf_physical::fabric::estimate_panel_heights(&path, minimum) else {
            break;
        };
        if next.len() != count {
            return Err("Panel count changed during estimation".into());
        }
        let grown: Vec<_> = next
            .iter()
            .enumerate()
            .map(|(k, &n)| n.max(heights.get(k).copied().unwrap_or_default()))
            .collect();
        if grown == heights || grown.iter().sum::<usize>() > 1024 {
            break;
        }
        heights = grown;
        set_rows(&mut pilot, &heights, minimum);
        set_rows(recipe, &heights, minimum);
    }
    Ok(())
}

/// Search isolated copies of a filled, verified implementation. The caller
/// must supply freshly computed or independently authenticated sidecars.
/// Acceptance only permits re-verification, never publication or signoff.
pub fn tune_postfill(
    db: &Database,
    out: &Path,
    limit: usize,
    t: &Value,
    pex: &Value,
) -> Result<Value> {
    if phases(db) != TIMED
        || db.current().revision != 6
        || db.current().stage != "verify"
        || !(1..=8).contains(&limit)
    {
        return Err("Expected a verified timed block and 1..8 candidates".into());
    }
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| "Choose an existing parent directory")?;
    if parent
        .ancestors()
        .any(|p| p.join("r0/manifest.json").is_file())
    {
        return Err("Choose an output outside the database".into());
    }
    let p = db.json(0, ASSET)?;
    let s = db.json(4, "artifacts/synth.json")?;
    let pre = db.json(5, "timing.json")?;
    check_inputs(db, &s, &pre, t, pex)?;
    let input = |key: &str| {
        db.json(
            0,
            &format!("inputs/{}", p[key].as_str().ok_or("Missing design input")?),
        )
    };
    let map = input("map")?;
    let tech = input("tech")?;
    let mut recipes = if p.get("electrical_eco").is_some()
        && s["cts"]["input_mapped_sha256"].is_string()
        && t["status"] == "INCONCLUSIVE"
    {
        drive::recipes(&p, &s, t, &tech)?
    } else if p["repeater_master"].is_string()
        && p["signal_fanout"].is_u64()
        && p.get("electrical_eco").is_none()
        && s["cts"]["input_mapped_sha256"].is_string()
        && t["status"] == "INCONCLUSIVE"
    {
        let existing: BTreeSet<String> = match p.get("repeat_nets") {
            Some(v) => serde_json::from_value(v.clone()).map_err(|_| "Invalid repeater set")?,
            None => BTreeSet::new(),
        };
        targets(&s, &map, t, pex)?
            .into_iter()
            .map(|mut nets| {
                nets.extend(existing.iter().cloned());
                json!({"preserve_tree":true,"repeat_nets":nets})
            })
            .collect()
    } else {
        vec![]
    };
    recipes.truncate(limit);
    fs::create_dir(out).map_err(|_| "Choose a new search directory")?;
    let mut report = json!({
        "schema":"siliconforge.timing-tuning.v1","scope":"post_fill_driven_search",
        "base_head":db.current().head,"base_binding":t["binding"],"base":metrics(t),"pre_fill_base":metrics(&pre),
        "status":"NO_ELIGIBLE_PLAN","accepted":false,"candidates":[],"selected":null,
        "requires_postfill_recheck":true,"release_allowed":false,"human_approval":"PENDING","waivers_applied":0
    });
    if !recipes.is_empty() {
        let profile = (limit >= 2 && p["electrical_eco"].is_object())
            .then(|| sensitivity::Profile::from_pex(pex))
            .transpose()?;
        if let Some(model) = &profile {
            report["sensitivity_model"] = model.describe(&t["binding"]);
            report["candidate_budget"] = json!(limit);
        }
        let probe = out.join("probe");
        let mut refined = false;
        let run = explore::guided(
            &probe,
            limit,
            |i, rows| {
                if i == 1
                    && let Some(next) = sensitivity::refine(&recipes[0], &rows[0]["sensitivity"])
                {
                    recipes.insert(i, next);
                    recipes.truncate(limit);
                    refined = true;
                }
                let Some(recipe) = recipes.get_mut(i) else {
                    return Ok(None);
                };
                fit_rows(db, out, &p, &tech, recipe, i, i == 1 && refined)?;
                materialize(db, &out.join(format!("input-{i}")), &p, &tech, recipe).map(Some)
            },
            |i, project, state, lib, sdc| {
                let Some(model) = &profile else {
                    return Value::Null;
                };
                model
                    .assess(i == 0, project, &tech, state, lib, sdc)
                    .unwrap_or_else(|e| {
                        json!({"scope":"layer_average_sensitivity_only","available":false,
                    "reason":e,"release_allowed":false,"requires_postfill_recheck":true})
                    })
            },
        )?;
        let mut rows = vec![];
        let mut best = None;
        for (i, recipe) in recipes.iter().enumerate() {
            let mut row = run["candidates"][i].clone();
            if i == 1 && refined {
                row["refined_from"] = json!(0);
            }
            row["plan"] = recipe.clone();
            row["accepted"] = false.into();
            row["timing_stage"] = "pre_fill_routing".into();
            if row["status"] != "ERROR" {
                let raw = read(&probe.join(format!("case-{i}/timing.json")), 64 << 20)?;
                let after: Value =
                    serde_json::from_slice(&raw).map_err(|_| "Invalid candidate STA")?;
                row["timing_sha256"] = digest(&raw).into();
                row["timing"] = metrics(&after);
                if let Some(plan) = recipe.get("electrical_eco") {
                    let replay = read_json(&probe.join(format!("case-{i}/stream/synth.json")))?;
                    drive::check_replay(&s, &replay, plan, &row["mapped_sha256"])?;
                }
                // Compare each re-routed design to the original pre-fill report.
                // Only the next independently filled layout can prove closure.
                let ok = row["input_mapped_sha256"] == s["cts"]["input_mapped_sha256"]
                    && row["mapped_sha256"] == after["mapped_sha256"]
                    && row["mapped_sha256"] != s["mapped_sha256"]
                    && row["status"] == "PASS"
                    && after["status"] == "PASS"
                    && after["release_allowed"] == false
                    && matches_corners(&pre, &after)
                    && feedback::safe_timing(&pre, &after);
                if ok {
                    row["accepted"] = true.into();
                    let rank = (score(&after), sensitivity::risk(&row["sensitivity"]));
                    if best.is_none_or(|(_, previous)| rank < previous) {
                        best = Some((i, rank));
                    }
                }
            }
            rows.push(row);
        }
        report["status"] = if rows.iter().all(|r| r["status"] == "ERROR") {
            "UNIMPLEMENTABLE"
        } else {
            "REJECTED"
        }
        .into();
        if let Some((i, _)) = best {
            let project = materialize(db, &out.join("best"), &p, &tech, &recipes[i])?;
            if digest(&read(&project, 1 << 20)?) != rows[i]["project_sha256"] {
                return Err("Selected project changed".into());
            }
            report["accepted"] = true.into();
            report["selected"] = i.into();
            report["project"] = "best/project.json".into();
            report["status"] = "IMPROVED".into();
        }
        report["candidates"] = Value::Array(rows);
    }
    write_json(&out.join("feedback.json"), &report)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cap_band_stays_in_driver_family_and_skips_inserted_or_buffered_nets() {
        let map = json!({"cells":{"INV":{"pins":{"Y":"Z"}},"XOR2":{"pins":{"Y":"Q"}}}});
        let gate = |kind, master, pins| json!({"kind":kind,"master":master,"pins":pins});
        let s = json!({"wires":["first","root","slow","near","light","other"],
          "cts":{"buffers":1,"signal_inverters":0,"signal_groups":[{"root":"root"}]},
          "instances":[gate("INV","m1",json!({"Z":"first"})),gate("XOR2","m2",json!({"Q":"root"})),
          gate("XOR2","m2",json!({"Q":"slow"})),gate("XOR2","m2",json!({"Q":"near"})),
          gate("XOR2","m2",json!({"Q":"light"})),gate("INV","m1",json!({"Z":"other"}))]});
        let mut pex = json!({"nets":{"slow":{"base_cap_ff":100.},"near":{"base_cap_ff":90.},
            "light":{"base_cap_ff":88.},"other":{"base_cap_ff":120.}}});
        let t = json!({"slow_pins_ps":{"x":{"net":"slow","value":12,"limit":10},
            "y":{"net":"first","value":18,"limit":10}},"overloaded_pins_ff":{}});
        let sets = targets(&s, &map, &t, &pex).unwrap();
        assert_eq!(json!(sets[0]), json!(["near", "slow"]));
        assert_eq!(json!(sets[1]), json!(["slow"]));
        assert_eq!(json!(sets[2]), json!(["light", "near", "slow"]));
        assert_eq!(sets.len(), 3);
        pex["nets"]["near"]["base_cap_ff"] = json!(-1.);
        assert!(targets(&s, &map, &t, &pex).is_err());
    }
    #[test]
    fn corner_identity_and_coverage_are_mandatory() {
        let base = json!({"top":"x","synthetic":false,"period_ns":5.0,"corners":[
            {"corner":"slow","sdc_sha256":"a","library_sha256":"b","period_ns":5.0,
            "synthetic":false,"setup":{"endpoints":3},"hold":{"endpoints":3}}]});
        assert!(matches_corners(&base, &base));
        for key in [
            "corner",
            "sdc_sha256",
            "library_sha256",
            "period_ns",
            "synthetic",
            "setup",
            "hold",
        ] {
            let mut wrong = base.clone();
            wrong["corners"][0][key] = Value::Null;
            assert!(!matches_corners(&base, &wrong));
        }
    }
}
