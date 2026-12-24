//! Separate, read-only timing runs pinned to one verified database head.
//! A signed-off extraction is never inferred from a file name or a timing pass.
use super::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    schema: String,
    verify_head: String,
    checked_sha256: String,
    source_sha256: String,
    mode: Mode,
    corners: Vec<Corner>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    External,
    Replay,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRef {
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Corner {
    corner: String,
    spef: FileRef,
    inventory: Option<FileRef>,
    rc_corner: Option<String>,
}

fn pinned(root: &Path, f: &FileRef, limit: u64) -> Result<Vec<u8>> {
    let p = safe_path(root, &f.file)?;
    let b = read(&p, limit)?;
    if b.is_empty() || digest(&b) != f.sha256 {
        return Err("Missing or changed timing input".into());
    }
    Ok(b)
}
fn hash(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn inventory_ok(m: &Value, binding: &Value, c: &Corner) -> bool {
    m["schema"] == "siliconforge.pex.v1"
        && m["scope"] == "external_rc_inventory"
        && m["binding"] == *binding
        && m["status"] == "EXTRACTED"
        && m["format"] == "SPEF"
        && m["extraction_stage"] == "r6"
        && m["extracted_layout_sha256"] == binding["checked_sha256"]
        && m["netlist_sha256"] == c.spef.sha256
        && hash(&m["netlist_sha256"])
        && m["excluded_nets"].as_array().is_some_and(Vec::is_empty)
        && m["release_allowed"] == false
        && m["sta_backannotated"] == false
        && m["human_approval"] == "PENDING"
        && m["engine"].as_str().is_some_and(|s| !s.trim().is_empty())
        && c.rc_corner
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty() && m["corner"] == *s)
        && [
            "receipt_sha256",
            "log_sha256",
            "deck_sha256",
            "technology_sha256",
        ]
        .iter()
        .all(|k| hash(&m[*k]))
        && m["nets"].as_u64().is_some_and(|n| n > 0)
        && m.get("negative_resistors").is_none_or(|n| n == 0)
}

fn apply_review(t: &mut Value, replay: bool, mut reasons: BTreeSet<String>) -> Result<()> {
    for reason in t["review_reasons"]
        .as_array()
        .ok_or("Missing SPEF review")?
    {
        reasons.insert(reason.as_str().ok_or("Invalid review item")?.to_owned());
    }
    if !replay && reasons.contains("INTERNAL_SPEF_REPLAY") {
        return Err("An internal SPEF export is only accepted in replay mode".into());
    }
    if !reasons.is_empty() {
        t["status"] = json!("INCONCLUSIVE");
        for c in t["corners"].as_array_mut().ok_or("Missing SPEF corners")? {
            c["status"] = json!("INCONCLUSIVE");
        }
    }
    t["review_reasons"] = json!(reasons);
    Ok(())
}

pub fn backannotate(
    root: &Path,
    profile: &Path,
    out: &Path,
    expected: Option<&str>,
) -> Result<Value> {
    super::postfill::destination(root, out)?;
    let db = open(root)?;
    let r = db.current();
    let v = &r.data["verification"];
    let raw = read(profile, 1 << 20)?;
    let pin = digest(&raw);
    let ticket: Ticket = serde_json::from_slice(&raw).map_err(|_| "Invalid timing ticket")?;
    if expected.is_some_and(|p| p != pin)
        || ticket.schema != "siliconforge.spef-plan.v1"
        || r.revision != 6
        || r.stage != "verify"
        || r.head != ticket.verify_head
        || ticket.checked_sha256 != r.data["checked_sha256"]
        || ticket.source_sha256 != v["source_sha256"]
        || v["lvs"] != "PASS"
        || v["lvs_count"] != 0
        || !(1..=16).contains(&ticket.corners.len())
    {
        return Err("Require matching r6 GDS, source and clean LVS".into());
    }
    let report = db.json(6, "result.json")?;
    if report["checked"]["layout_sha256"] != ticket.checked_sha256
        || report["checked"]["lvs"]["status"] != "PASS"
        || report["checked"]["lvs"]["count"] != 0
        || report["input_sha256"]["source.cdl"] != ticket.source_sha256
        || report["outcome"] != "CHECKED"
        || report["release_allowed"] != false
        || report["run_id"] != v["run_id"]
        || report["kit"]["stack"] != v["stack"]
        || report["kit"]
            .get("stack_confirmed")
            .is_some_and(|x| x != &v["stack_confirmed"])
        || ["drc", "erc"].iter().any(|k| {
            report["checked"][*k]["status"] != v[*k]
                || report["checked"][*k]["count"] != v[format!("{k}_count")]
        })
        || digest(&db.asset(6, "input.gds", 512 << 20)?) != ticket.checked_sha256
        || digest(&db.asset(6, "source.cdl", 128 << 20)?) != ticket.source_sha256
    {
        return Err("Inconsistent physical evidence".into());
    }
    let mut binding = json!({"top":report["cell"],"run_id":v["run_id"],"verify_head":r.head,
        "stack":v["stack"],"stack_confirmed":v["stack_confirmed"],"checked_sha256":ticket.checked_sha256,
        "source_sha256":ticket.source_sha256});
    let parent = profile.parent().unwrap_or(Path::new("."));
    let mut bytes = 0usize;
    let mut maps = BTreeMap::new();
    let mut reasons = BTreeSet::<String>::new();
    let mut pins = vec![];
    let mut inventories = BTreeMap::new();
    let replay = ticket.mode == Mode::Replay;
    if replay {
        reasons.insert("LOCAL_REPLAY".into());
    }
    if v["stack_confirmed"] != true {
        reasons.insert("STACK_UNCONFIRMED".into());
    }
    if v["drc"] != "PASS" || v["erc"] != "PASS" || v["drc_count"] != 0 || v["erc_count"] != 0 {
        reasons.insert("PHYSICAL_REVIEW".into());
    }
    for c in &ticket.corners {
        if c.corner.is_empty() || maps.contains_key(&c.corner) {
            return Err("Duplicate or missing corner".into());
        }
        let data = pinned(parent, &c.spef, 128 << 20)?;
        bytes += data.len();
        if bytes > 512 << 20 {
            return Err("Timing inputs exceed total limit".into());
        }
        match (&c.inventory, replay) {
            (None, true) if c.rc_corner.is_none() => {}
            (Some(file), false) => {
                let m: Value = serde_json::from_slice(&pinned(parent, file, 4 << 20)?)
                    .map_err(|_| "Invalid RC inventory")?;
                if !inventory_ok(&m, &binding, c) {
                    return Err("Unmatched r6 SPEF inventory".into());
                }
                if m["extractor_warnings"] != 0 {
                    reasons.insert("CHECK_EXTRACTOR_WARNINGS".into());
                }
                inventories.insert(c.corner.clone(), m);
            }
            _ => {
                return Err(
                    "Provide one matching inventory per external SPEF, none for replay".into(),
                );
            }
        }
        pins.push(
            json!({"corner":c.corner,"rc_corner":c.rc_corner,"spef_sha256":c.spef.sha256,
            "inventory_sha256":c.inventory.as_ref().map(|f| &f.sha256)}),
        );
        maps.insert(c.corner.clone(), data);
    }
    let lib = db.asset(0, "timing-library.json", 32 << 20)?;
    let sdc = db.asset(0, "constraints.sdc", 1 << 20)?;
    let before = db.json(5, "timing.json")?;
    let b = &before["binding"];
    let synth = db.json(4, "artifacts/synth.json")?;
    let build = db.json(4, "state.json")?["build"].take();
    if b["stream_head"] != db.history()[4].head
        || b["layout_sha256"] != build["layout_sha256"]
        || b["mapped_sha256"] != synth["mapped_sha256"]
        || b["mapped_sha256"] != build["mapped_sha256"]
        || b["sdc_sha256"] != digest(&sdc)
        || b["library_sha256"] != digest(&lib)
        || synth["top"] != binding["top"]
    {
        return Err("Stale timing inputs".into());
    }
    for k in [
        "stream_head",
        "layout_sha256",
        "library_sha256",
        "sdc_sha256",
        "project_sha256",
        "mapped_sha256",
    ] {
        binding[k] = b[k].clone();
    }
    binding["profile_sha256"] = json!(pin);
    binding["stage"] = json!(if replay {
        "spef_replay"
    } else {
        "external_spef"
    });
    let mut t = sf_sta::analyze_spef(
        &synth,
        &build,
        &lib,
        std::str::from_utf8(&sdc).map_err(|_| "Invalid timing constraints")?,
        &maps,
    )?;
    let rc = t["parasitics"].clone();
    for corner in t["corners"]
        .as_array()
        .ok_or("Missing SPEF corner reports")?
    {
        if replay {
            continue;
        }
        let key = corner["corner"].as_str().ok_or("Missing corner name")?;
        let m = inventories.get(key).ok_or("Missing corner inventory")?;
        let par = &corner["parasitics"];
        let matches = |a: &Value, b: &Value| {
            a.as_f64().zip(b.as_f64()).is_some_and(|(x, y)| {
                x >= 0. && y >= 0. && (x - y).abs() <= 1e-8 * x.abs().max(y.abs()).max(1e-12)
            })
        };
        if par["nets"] != m["nets"]
            || par["spef_sha256"] != m["netlist_sha256"]
            || par["sections"] != m["resistors"]
            || !matches(&par["total_res_ohm"], &m["resistance_ohm"])
            || !matches(&par["unique_cap_ff"], &m["capacitance_ff"])
        {
            return Err("SPEF elements differ from the imported inventory".into());
        }
    }
    if t["sta_backannotated"] != true
        || t["estimated"] != true
        || t["release_allowed"] != false
        || rc["coverage_pct"] != 100
        || ["period_ns", "instances", "timed_nets"]
            .iter()
            .any(|k| before[*k].is_null() || before[*k] != t[*k])
        || ["setup", "hold"]
            .iter()
            .any(|k| before[*k]["endpoints"] != t[*k]["endpoints"])
    {
        return Err("Changed coverage or unmatched SPEF net inventory".into());
    }
    apply_review(&mut t, replay, reasons)?;
    t["binding"] = binding.clone();
    let data = serde_json::to_vec(&t).map_err(|e| e.to_string())?;
    let m = json!({"schema":"siliconforge.backannotate.v1","binding":binding,"top":synth["top"],
        "estimated":true,"sta_backannotated":true,"external":!replay,"status":t["status"],
        "timing_status":t["timing_status"],"review_reasons":t["review_reasons"],"sources":pins,
        "setup_ns":t["setup"]["wns_ns"],"hold_ns":t["hold"]["wns_ns"],
        "nets":rc["nets"],"terminals":rc["terminals"],"coverage_pct":rc["coverage_pct"],
        "distinct_networks":rc["distinct_networks"],"corners":maps.len(),
        "files":{"timing.json":digest(&data),"plan.json":pin},"human_approval":"PENDING","release_allowed":false});
    if open(root)?.current().head != r.head || read(profile, 1 << 20)? != raw {
        return Err("Timing head or plan changed".into());
    }
    fs::create_dir(out).map_err(|_| "Cannot reserve a new analysis directory")?;
    write(&out.join("timing.json"), &data)?;
    write(&out.join("plan.json"), &raw)?;
    write_json(&out.join("manifest.json"), &m)?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_is_consistent_across_all_corners() {
        let mut t = json!({"status":"PASS","review_reasons":[],"corners":[{"status":"PASS","timing_status":"PASS"},{"status":"PASS","timing_status":"PASS"}]});
        apply_review(&mut t, true, BTreeSet::from(["LOCAL_REPLAY".to_owned()])).unwrap();
        assert_eq!(t["status"], "INCONCLUSIVE");
        for c in t["corners"].as_array().unwrap() {
            assert_eq!(c["status"], "INCONCLUSIVE");
            assert_eq!(c["timing_status"], "PASS");
        }
        t["review_reasons"] = json!(["INTERNAL_SPEF_REPLAY"]);
        assert!(apply_review(&mut t, false, BTreeSet::new()).is_err());
    }
    #[test]
    fn reject_other_layout_corner_or_incomplete_inventory() {
        let pin = "a".repeat(64);
        let b = json!({"checked_sha256":pin});
        let mut m = json!({"schema":"siliconforge.pex.v1","status":"EXTRACTED","binding":b,
            "extraction_stage":"r6","extracted_layout_sha256":pin,"scope":"external_rc_inventory",
            "excluded_nets":[],"format":"SPEF","netlist_sha256":pin,"receipt_sha256":pin,"corner":"min",
            "deck_sha256":pin,"technology_sha256":pin,"log_sha256":pin,"release_allowed":false,"sta_backannotated":false,
            "human_approval":"PENDING","engine":"demo","nets":1});
        let c = Corner {
            corner: "slow".into(),
            rc_corner: Some("min".into()),
            spef: FileRef {
                file: "t.spef".into(),
                sha256: pin,
            },
            inventory: None,
        };
        assert!(inventory_ok(&m, &b, &c));
        for (key, value) in [
            ("extraction_stage", json!("r4")),
            ("extracted_layout_sha256", json!("other")),
            ("corner", json!("max")),
            ("format", json!("DSPF")),
            ("release_allowed", json!(true)),
            ("negative_resistors", json!(1)),
            ("receipt_sha256", json!(null)),
        ] {
            let prev = m[key].clone();
            m[key] = value;
            assert!(!inventory_ok(&m, &b, &c));
            m[key] = prev;
        }
    }
}
