//! Read-only STA → routed object joins. Object IDs have the sf-db namespace
//! (pin:, port:, inst:, net:, wire:, via:) and are scoped to a design revision.
//! A trace is display evidence only. Never accept one as authority for an ECO.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sf_core::sha256::digest;
use sf_db::Result;
use std::{collections::BTreeSet, path::Path};

pub(crate) mod binding;
mod physical;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PathTrace {
    pub top: String,
    pub head: String,
    pub gds_sha256: String,
    pub dbu_per_micron: u32,
    pub hold: bool,
    pub post_fill: bool,
    /// Actual corner name even when the worst corner was requested.
    pub corner: String,
    pub wns_ns: f64,
    pub startpoint: String,
    pub endpoint: String,
    /// In timing order, including propagated launch-clock nodes.
    pub nodes: Vec<TraceNode>,
    /// IDs without a verified terminal anchor or routed geometry.
    pub missing: Vec<String>,
    pub bounds: [i64; 4],
    /// Binds follow-up requests to the exact STA bytes, including sidecars.
    pub timing_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TraceNode {
    pub id: String,
    pub net: String,
    pub instance: Option<String>,
    pub anchor: Option<[i64; 2]>,
    /// All routed shapes of this node's net, including fanout branches.
    /// Not a shortest-path reconstruction. One shape ID per box in order.
    pub boxes: Vec<[i64; 4]>,
    pub shape_ids: Vec<String>,
}

impl TraceNode {
    pub fn net_id(&self) -> String {
        format!("net:{}", self.net)
    }
    pub fn instance_id(&self) -> Option<String> {
        self.instance.as_ref().map(|name| format!("inst:{name}"))
    }
}

/// Resolve a named corner or the minimum WNS of *this* check across all
/// corners. The caller supplies its pinned revision and displayed GDS digest.
/// Run on a worker thread: the sealed routing checkpoint may be large.
pub fn resolve(
    db: &Path,
    head: &str,
    gds_sha256: &str,
    post_fill: bool,
    hold: bool,
    corner: Option<&str>,
) -> Result<PathTrace> {
    let snapshot = binding::Snapshot::load(db, head, gds_sha256, post_fill)?;
    let t = &snapshot.timing;
    let key = if hold { "hold" } else { "setup" };
    let selected = choose(t, key, corner)?;
    let p = &selected[key];
    let from = label(&p["startpoint"])?;
    let to = label(&p["endpoint"])?;
    let path = p["critical_path"].as_array().ok_or("Missing path")?;
    if !(2..=4096).contains(&path.len())
        || path.last().is_none_or(|v| v["id"] != to)
        || !path[..path.len() - 1].iter().any(|v| v["id"] == from)
    {
        return Err("Path and endpoint identities disagree".into());
    }
    let mut result = PathTrace {
        top: label(&t["top"])?.into(),
        head: head.into(),
        gds_sha256: gds_sha256.into(),
        dbu_per_micron: snapshot.units,
        hold,
        post_fill,
        corner: label(&selected["corner"])?.into(),
        wns_ns: slack(p)?,
        startpoint: from.into(),
        endpoint: to.into(),
        nodes: Vec::new(),
        missing: Vec::new(),
        bounds: [0; 4],
        timing_sha256: snapshot.timing_sha256.clone(),
    };
    let state = snapshot.state(db)?;
    physical::locate(&mut result, &state, &snapshot, path)?;
    snapshot.recheck(db, head)?;
    Ok(result)
}

fn label(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 512 && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| "Invalid path object or corner name".into())
}

fn slack(p: &Value) -> Result<f64> {
    let v = p["wns_ns"].as_f64().ok_or("Missing WNS")?;
    let n = p["violations"].as_u64().ok_or("Missing violation count")?;
    if !v.is_finite()
        || (v < 0.) != (n > 0)
        || p["endpoints"].as_u64().is_none_or(|m| m == 0 || m < n)
    {
        return Err("Conflicting timing evidence".into());
    }
    Ok(v)
}

fn choose<'a>(report: &'a Value, key: &str, corner: Option<&str>) -> Result<&'a Value> {
    let mut names = BTreeSet::new();
    let corners = match report.get("corners") {
        None => std::slice::from_ref(report),
        Some(Value::Array(rows)) if !rows.is_empty() => rows.as_slice(),
        _ => return Err("Missing timing corners".into()),
    };
    let mut min = f64::INFINITY;
    let mut selected = None;
    let mut aggregate = None;
    for row in corners {
        let name = label(&row["corner"])?;
        let check = &row[key];
        if !names.insert(name)
            || check.get("corner").is_some_and(|n| n != name)
            || ["top", "sdc_sha256", "mapped_sha256", "period_ns"]
                .iter()
                .any(|k| row[*k] != report[*k])
        {
            return Err("Ambiguous or stale timing corner".into());
        }
        min = min.min(slack(check)?);
        if Some(name) == corner {
            selected = Some(row);
        }
        if report[key]["corner"] == name || !report["corners"].is_array() {
            aggregate = Some(row);
        }
    }
    let worst = aggregate.ok_or("Worst corner not present")?;
    if slack(&report[key])? != min
        || slack(&worst[key])? != min
        || ["startpoint", "endpoint", "critical_path"]
            .iter()
            .any(|k| report[key][*k] != worst[key][*k])
    {
        return Err("Worst path disagrees with corner evidence".into());
    }
    if corner.is_none() {
        return Ok(worst);
    }
    selected.ok_or_else(|| "Requested corner not found".into())
}
