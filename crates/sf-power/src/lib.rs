//! Static, resistive screening of routed SiliconForge standard-cell power grids.
//! A model is an explicit scenario. No report returned here grants signoff.
mod conditions;
mod geometry;
mod grid;
mod solver;
use serde::Deserialize;
use serde_json::{Value, json};
use sf_core::sha256::digest;
use sf_db::{Database, read, write};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
type Layer = [u16; 2];
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metal {
    layer: Layer,
    width_dbu: u32,
    sheet_ohm: f64,
    max_dc_ma: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Via {
    layer: Layer,
    cut_dbu: u32,
    ohm: f64,
    max_dc_ma: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    schema: String,
    scenario: String,
    layout_sha256: String,
    positive: String,
    return_net: String,
    nominal_v: f64,
    max_drop_mv: f64,
    rail_label_datatype: u16,
    resistance_source: String,
    current_source: String,
    limit_source: String,
    pad_source: String,
    metal: [Metal; 4],
    via: [Via; 3],
    #[serde(default, deserialize_with = "conditions::unique")]
    sources_dbu: BTreeMap<String, Vec<[i32; 2]>>,
    #[serde(default, deserialize_with = "conditions::unique")]
    current_ua: BTreeMap<String, f64>,
    #[serde(default, deserialize_with = "conditions::present")]
    operating_point: Option<conditions::OperatingPoint>,
}

fn finite(v: f64) -> bool {
    v.is_finite() && (1e-12..=1e9).contains(&v)
}
impl Model {
    fn validate(&self, t: &geometry::Tech) -> Result<()> {
        if t.schema != "siliconforge.fabric.v1"
            || [
                &self.scenario,
                &self.positive,
                &self.return_net,
                &self.resistance_source,
                &self.current_source,
                &self.limit_source,
                &self.pad_source,
            ]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 2048)
            || self.positive == self.return_net
            || !t.supply.contains(&self.positive)
            || !t.supply.contains(&self.return_net)
            || !finite(self.nominal_v)
            || !finite(self.max_drop_mv)
            || self.max_drop_mv >= self.nominal_v * 1e3
            || t.dbu_per_micron == 0
            || self.sources_dbu.len() != 2
            || t.supply.iter().any(|k| {
                self.sources_dbu
                    .get(k)
                    .is_none_or(|v| v.is_empty() || v.len() > 4096)
            })
            || self.current_ua.is_empty()
            || self
                .current_ua
                .values()
                .any(|&v| v < 0. || !v.is_finite() || v > 1e9)
            || !finite(self.current_ua.values().sum::<f64>())
            || t.metals
                .iter()
                .chain(&t.vias)
                .collect::<BTreeSet<_>>()
                .len()
                != 7
        {
            return Err("Invalid power scenario, rails, current, provenance or voltage".into());
        }
        for (i, m) in self.metal.iter().enumerate() {
            if m.layer != t.metals[i]
                || m.width_dbu == 0
                || !finite(m.sheet_ohm)
                || !finite(m.max_dc_ma)
            {
                return Err("Invalid metal model or layer order".into());
            }
        }
        for (i, v) in self.via.iter().enumerate() {
            if v.layer != t.vias[i]
                || v.cut_dbu == 0
                || v.cut_dbu > self.metal[i].width_dbu
                || v.cut_dbu > self.metal[i + 1].width_dbu
                || !finite(v.ohm)
                || !finite(v.max_dc_ma)
            {
                return Err("Invalid via model or layer order".into());
            }
        }
        Ok(())
    }
}
fn decode<T: serde::de::DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|e| format!("Malformed power input: {e}"))
}
fn target(root: &Path, out: &Path) -> Result<()> {
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()
        .map_err(|_| "Output parent must exist")?;
    if std::fs::symlink_metadata(out).is_ok()
        || parent.starts_with(root.canonicalize().map_err(|_| "Missing database")?)
        || parent
            .ancestors()
            .any(|p| p.join("r0/manifest.json").exists())
    {
        return Err("Choose an unused destination outside any design database".into());
    }
    Ok(())
}

fn calculate(t: &geometry::Tech, m: &Model, grids: &[geometry::Grid; 2]) -> Result<(Value, Value)> {
    let high = usize::from(t.supply[1] == m.positive);
    let vdd = grid::analyze_net(&m.positive, &grids[high], m)?;
    let gnd = grid::analyze_net(&m.return_net, &grids[1 - high], m)?;
    let mut points = vec![];
    let mut ir_count = 0;
    let mut worst = 0.;
    let mut worst_cell = Value::Null;
    for (inst, &(drop, xy)) in &vdd.drops {
        let &(bounce, p) = gnd.drops.get(inst).ok_or("Mismatched VDD and VSS loads")?;
        let mv = drop + bounce;
        let value = json!({"instance":inst,"positive_xy_dbu":xy,"return_xy_dbu":p,"load_ua":m.current_ua[inst],
            "supply_loss_mv":drop,"ground_rise_mv":bounce,"total_drop_mv":mv,"effective_v":m.nominal_v-mv*1e-3,
            "ir_violation":mv>m.max_drop_mv});
        if mv > worst || worst_cell.is_null() {
            worst = mv;
            worst_cell = value.clone()
        }
        if mv > m.max_drop_mv {
            ir_count += 1
        }
        points.push(value)
    }
    let mut marks = vdd.markers;
    marks.extend(gnd.markers);
    let status = if ir_count == 0 && marks.is_empty() {
        "ESTIMATED_WITHIN_LIMITS"
    } else {
        "ESTIMATED_VIOLATIONS"
    };
    let total = m.current_ua.values().sum::<f64>() * 1e-3;
    let peak = vdd.summary["max_em_utilization"]
        .as_f64()
        .unwrap()
        .max(gnd.summary["max_em_utilization"].as_f64().unwrap());
    let summary = json!({"schema":"siliconforge.power.v1","scenario":m.scenario,"status":status,
        "estimated":true,"release_allowed":false,"human_approval":"PENDING","waivers_applied":0,
        "scope":"static_dc_standard_cell_grid","dbu_per_micron":t.dbu_per_micron,"active_loads":points.len(),
        "nominal_v":m.nominal_v,"total_current_ma":total,"nominal_power_mw":total*m.nominal_v,
        "max_drop_mv":worst,"max_drop_percent":worst/(m.nominal_v*10.),"ir_limit_mv":m.max_drop_mv,
        "worst_cell":worst_cell,"ir_violations":ir_count,"em_violations":marks.len(),"max_em_utilization":peak,
        "supply":vdd.summary,"return":gnd.summary,
        "assumptions":{"resistance":m.resistance_source,"current":m.current_source,
            "thresholds":m.limit_source,"pad_placement":m.pad_source},
        "limitations":["Routed r4 grid, no post-fill metal effects or signoff extraction",
            "Ideal sources, constant cell currents at rail midpoints, no package impedance, transient droop, self-heating or body bias",
            "Coaxial via landings use a transfer-current proxy. Width-specific DC limits only, no AC, peak, RMS or via direction rules",
            "A nonpositive effective voltage invalidates the operating-point assumption"]});
    let detail = json!({"schema":"siliconforge.power-points.v1","release_allowed":false,"estimated":true,
        "cells":points,"em_markers":marks});
    Ok((summary, detail))
}

/// Read a sealed r4-or-later design, check actual GDS connectivity at the
/// specified row/access/stripe/ring interfaces, and write a new side report.
pub fn analyze(root: &Path, profile: &Path, out: &Path) -> Result<Value> {
    target(root, out)?;
    let bytes = read(profile, 32 << 20)?;
    let mut model: Model = decode(&bytes)?;
    let db = Database::open(root)?;
    let rev = db.history().get(4).ok_or("Stream revision required")?;
    let project = db.asset(0, "inputs/project.json", 1 << 20)?;
    let spec: Value = decode(&project)?;
    let tech = spec["tech"].as_str().ok_or("Missing fabric technology")?;
    let tech_bytes = db.asset(0, &format!("inputs/{tech}"), 2 << 20)?;
    let t: geometry::Tech = decode(&tech_bytes)?;
    let metadata = conditions::resolve(&mut model)?;
    model.validate(&t)?;
    let b: geometry::Build = decode(&db.asset(4, "artifacts/build.json", 512 << 20)?)?;
    let gds = db.asset(4, "artifacts/layout.gds", 512 << 20)?;
    if rev.stage != "stream"
        || b.schema != "siliconforge.fabric-result.v1"
        || spec["sha256"][tech] != digest(&tech_bytes)
        || b.project_sha256 != digest(&project)
        || rev.data["project_sha256"] != b.project_sha256
        || rev.data["layout_sha256"] != b.layout_sha256
        || b.layout_sha256 != digest(&gds)
        || model.layout_sha256 != b.layout_sha256
        || b.dbu_per_micron != t.dbu_per_micron
        || b.release_allowed
        || rev.data["release_allowed"] != false
    {
        return Err("Power scenario, technology, project, GDS or stream mismatch".into());
    }
    let doc = sf_gds::decode(&gds).map_err(|e| e.to_string())?;
    let grids = geometry::extract(&b, &t, &model, &doc)?;
    drop(doc);
    let (mut result, mut detail) = calculate(&t, &model, &grids)?;
    if let Some(metadata) = metadata {
        result["source_model"] = json!("series_contacts");
        result["operating_point"] = metadata;
        result["limitations"][1] = json!(
            "Independent DC contact and package series resistances, average cell currents at rail midpoints. No shared package mesh, transient droop, self-heating or body bias"
        );
        result["limitations"].as_array_mut().unwrap().push(json!(
            "Activity, material data, temperature range, DC limits and contact map are operator inputs. No automatic measurement or process qualification"
        ));
    }
    result["top"] = json!(b.top);
    result["binding"] = json!({"stage":"stream","stream_head":rev.head,
        "project_sha256":b.project_sha256,"layout_sha256":b.layout_sha256,
        "profile_sha256":digest(&bytes),"tech_sha256":digest(&tech_bytes)});
    detail["binding"] = result["binding"].clone();
    let points = serde_json::to_vec(&detail).map_err(|e| e.to_string())?;
    result["files"] = json!({"profile.json":digest(&bytes),"points.json":digest(&points)});
    std::fs::create_dir(out).map_err(|_| "Cannot create new power report directory")?;
    write(&out.join("profile.json"), &bytes)?;
    write(&out.join("points.json"), &points)?;
    sf_db::write_json(&out.join("manifest.json"), &result)?;
    Ok(result)
}
