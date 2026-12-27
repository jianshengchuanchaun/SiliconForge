//! Read the selected ancestors and consumed assets only. Opening every object
//! index on a GUI follow-up would re-hash gigabytes of unrelated geometry.
use super::*;
use sf_db::{read, safe_path};

pub(super) struct Snapshot {
    pub timing: Value,
    pub timing_sha256: String,
    pub units: u32,
    pub die: [i64; 4],
    state_sha256: String,
    post_manifest: Option<String>,
}

fn hash(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| "Missing snapshot digest".into())
}
fn json(raw: &[u8]) -> Result<Value> {
    serde_json::from_slice(raw).map_err(|_| "Invalid tracing input".into())
}
fn file(db: &Path, name: &str, mib: u64) -> Result<Vec<u8>> {
    read(&safe_path(db, name)?, mib << 20)
}
fn checked(db: &Path, name: &str, expected: &str, mib: u64) -> Result<Vec<u8>> {
    let bytes = file(db, name, mib)?;
    if digest(&bytes) != expected {
        return Err(format!("Stale tracing asset {name}"));
    }
    Ok(bytes)
}

pub(crate) fn manifests(db: &Path, head: &str) -> Result<Vec<Value>> {
    let mut items: Vec<Value> = Vec::new();
    let mut prev = None;
    for (n, stage) in crate::TIMED.iter().enumerate() {
        if n == 6
            && !db
                .join("r6")
                .try_exists()
                .map_err(|_| "Cannot inspect verification revision")?
        {
            break;
        }
        let bytes = file(db, &format!("r{n}/manifest.json"), 1)?;
        let mut r = json(&bytes)?;
        if r["schema"] != "siliconforge.revision.v1"
            || r["revision"] != n
            || r["stage"] != *stage
            || r.get("parent").is_none()
            || r["parent"].as_str() != prev.as_deref()
            || r["data"]["release_allowed"] != false
            || (n > 0 && r["data"]["project_sha256"] != items[0usize]["data"]["project_sha256"])
        {
            return Err("Mismatched design revision chain".into());
        }
        let d = digest(&bytes);
        r["head"] = Value::String(d.clone());
        prev = Some(d);
        items.push(r);
    }
    if prev.as_deref() != Some(head)
        || db
            .join("r7")
            .try_exists()
            .map_err(|_| "Cannot inspect revision")?
    {
        return Err("Design revision changed, query the path again".into());
    }
    Ok(items)
}

fn sidecar(db: &Path) -> Result<&Path> {
    db.parent()
        .ok_or_else(|| "Missing postfill directory".into())
}

fn after(db: &Path, before: &Value, verify: &Value, gds: &str) -> Result<(Value, String, String)> {
    let root = sidecar(db)?;
    let bytes = file(root, "postfill/manifest.json", 1)?;
    let m = json(&bytes)?;
    let b = &m["binding"];
    if m["schema"] != "siliconforge.postfill.v1"
        || m["release_allowed"] != false
        || b["stage"] != "post_fill_estimate"
        || b["verify_head"] != verify["head"]
        || b["run_id"] != verify["data"]["verification"]["run_id"]
        || b["checked_sha256"] != gds
        || verify["data"]["checked_sha256"] != gds
        || verify["files"]["input.gds"] != gds
        || hash(&b["fill_sha256"])? != hash(&verify["files"]["fill-report.json"])?
        || hash(&b["pex_sha256"])? != hash(&m["files"]["extraction.json"])?
        || m["top"] != before["top"]
        || before["binding"]
            .as_object()
            .ok_or("Missing STA binding")?
            .iter()
            .any(|(k, v)| k != "stage" && b[k] != *v)
    {
        return Err("Post-fill timing does not match this GDS and verification revision".into());
    }
    let sha = hash(&m["files"]["timing.json"])?;
    let t = json(&checked(root, "postfill/timing.json", sha, 64)?)?;
    if t["binding"] != *b
        || t["period_ns"] != before["period_ns"]
        || hash(&m["files"]["postfill.spef"])? != hash(&t["parasitics"]["spef_sha256"])?
        || ["hold", "setup"]
            .iter()
            .any(|k| m["post"][*k]["wns_ns"] != t[*k]["wns_ns"])
    {
        return Err("Post-fill summary and path report disagree".into());
    }
    let old = before["corners"]
        .as_array()
        .ok_or("No before-fill corners")?;
    let new = t["corners"].as_array().ok_or("No after-fill corners")?;
    if old.len() != new.len()
        || old.iter().zip(new).any(|(a, b)| {
            [
                "corner",
                "nominal_c",
                "nominal_v",
                "library_sha256",
                "sdc_sha256",
                "mapped_sha256",
                "period_ns",
            ]
            .iter()
            .any(|k| a[*k].is_null() || a[*k] != b[*k])
                || ["hold", "setup"]
                    .iter()
                    .any(|k| a[*k]["endpoints"] != b[*k]["endpoints"])
        })
    {
        return Err("Post-fill corner coverage differs".into());
    }
    Ok((t, sha.into(), digest(&bytes)))
}

impl Snapshot {
    pub fn load(db: &Path, head: &str, gds: &str, post: bool) -> Result<Self> {
        let chain = manifests(db, head)?;
        let r = &chain[4];
        let s = &chain[5];
        let layout = hash(&r["data"]["layout_sha256"])?;
        let summary = &r["data"]["summary"];
        let mut sha = hash(&s["files"]["timing.json"])?.to_string();
        let mut timing = json(&checked(db, "r5/timing.json", &sha, 64)?)?;
        let b = &timing["binding"];
        if r["files"]["artifacts/layout.gds"] != layout
            || s["data"]["layout_sha256"] != layout
            || b["layout_sha256"] != layout
            || b["stream_head"] != r["head"]
            || hash(&b["mapped_sha256"])? != hash(&summary["mapped_sha256"])?
            || hash(&b["project_sha256"])? != hash(&r["data"]["project_sha256"])?
            || *b != s["data"]["timing"]["binding"]
            || b["stage"] != "pre_fill_routing"
            || hash(&timing["parasitics"]["spef_sha256"])? != hash(&s["files"]["routing.spef"])?
        {
            return Err("Routing and timing revisions disagree".into());
        }
        let mut post_manifest = None;
        if post {
            let verify = chain
                .get(6)
                .ok_or("Post-fill trace requires verification")?;
            let (t, h, m) = after(db, &timing, verify, gds)?;
            timing = t;
            sha = h;
            post_manifest = Some(m);
        } else if gds != layout {
            return Err("Pre-fill timing requires the original routed GDS".into());
        }
        if timing["schema"] != "siliconforge.sta.v1"
            || timing["top"] != summary["top"]
            || timing["release_allowed"] != false
            || timing["estimated"] != true
            || ["mapped_sha256", "sdc_sha256", "library_sha256"]
                .iter()
                .any(|k| timing[*k].as_str().is_none() || timing[*k] != timing["binding"][*k])
        {
            return Err("Timing inputs do not match path identity".into());
        }
        let units = summary["dbu_per_micron"]
            .as_u64()
            .filter(|n| (1..=1_000_000).contains(n))
            .ok_or("Invalid DBU conversion")? as u32;
        Ok(Self {
            timing,
            timing_sha256: sha,
            units,
            die: serde_json::from_value(summary["die"].clone()).map_err(|_| "Missing die")?,
            state_sha256: hash(&r["files"]["state.json"])?.into(),
            post_manifest,
        })
    }
    pub fn state(&self, db: &Path) -> Result<Vec<u8>> {
        checked(db, "r4/state.json", &self.state_sha256, 512)
    }
    pub fn recheck(&self, db: &Path, head: &str) -> Result<()> {
        manifests(db, head)?;
        if let Some(h) = &self.post_manifest {
            let root = sidecar(db)?;
            checked(root, "postfill/manifest.json", h, 1)?;
            checked(root, "postfill/timing.json", &self.timing_sha256, 64)?;
        }
        Ok(())
    }
}
