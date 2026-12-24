//! Place a single standard-cell row in exact DBU. Sites are defined by the
//! plan. A master's drawn geometry may extend beyond its placement footprint.
use super::{Bbox, Layer, Result, digest, json_input, load, valid_name};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sf_core::CellId;
use sf_gds::{Assembly, Placed, StreamBox, StreamLabel};
use std::{collections::BTreeMap, fs::File, io::Write, path::Path};

mod geometry;
mod input;
mod placement;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    schema: String,
    top: String,
    dbu_per_micron: i64,
    die: Bbox,
    origin: [i64; 2],
    width: i64,
    height: i64,
    site_width: i64,
    orient: String,
    masters: BTreeMap<String, i64>,
    cells: Vec<Active>,
    endcaps: Option<Caps>,
    tap: Option<Tap>,
    fillers: Option<Vec<String>>,
    library_sha256: Option<String>,
    #[serde(default)]
    rails: Vec<Rail>,
    #[serde(default)]
    boxes: Vec<Wire>,
    #[serde(default)]
    labels: Vec<Label>,
    #[serde(default)]
    ports: Vec<Port>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    name: String,
    master: String,
    /// Optional absolute site coordinate. Other cells must retain list order.
    x: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Caps {
    left: String,
    right: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tap {
    master: String,
    offset: i64,
    pitch: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rail {
    net: String,
    layer: Layer,
    text_layer: Layer,
    /// Local to an N-oriented master. An FS row mirrors the entire band.
    y: [i64; 2],
    #[serde(default)]
    check_masters: bool,
    strap: Option<Strap>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Strap {
    layer: Layer,
    via: Layer,
    cut: i64,
    pitch: i64,
    offset: i64,
    enclosure: i64,
    grid: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Port {
    name: String,
    layer: Layer,
    text_layer: Layer,
    rect: Bbox,
    at: Option<[i64; 2]>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    layer: Layer,
    rect: Bbox,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Label {
    layer: Layer,
    at: [i64; 2],
    text: String,
}

#[derive(Serialize)]
struct Site {
    name: String,
    master: String,
    role: &'static str,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    orient: String,
}

struct Row {
    plan: Plan,
    hash: String,
    instances: Vec<Site>,
    gaps: Vec<[i64; 2]>,
}

impl Plan {
    fn master_width(&self, name: &str) -> Result<i64> {
        self.masters
            .get(name)
            .copied()
            .ok_or_else(|| format!("No width declared for master {name}"))
    }

    fn validate(&self) -> Result<()> {
        let [x, y] = self.origin;
        let [l, b, r, t] = self.die;
        if self.schema != "siliconforge.row.v1"
            || !valid_name(&self.top)
            || self.dbu_per_micron <= 0
            || self.cells.is_empty()
            || !matches!(self.orient.as_str(), "N" | "FS")
        {
            return Err("Expected a named siliconforge.row.v1 row with active cells, positive DBU and N/FS orientation.".into());
        }
        if self.die.iter().any(|v| i32::try_from(*v).is_err())
            || x < l
            || y < b
            || x >= r
            || y >= t
            || self.width <= 0
            || self.width > r - x
            || self.height <= 0
            || self.height > t - y
            || self.site_width <= 0
            || self.width % self.site_width != 0
        {
            return Err(
                "Row must have positive site-aligned width and fit within a signed 32-bit die."
                    .into(),
            );
        }
        if self.masters.contains_key(&self.top)
            || self.masters.iter().any(|(name, &width)| {
                !valid_name(name) || width <= 0 || width % self.site_width != 0
            })
        {
            return Err("Invalid master name, top collision or off-site master width.".into());
        }
        if self.library_sha256.as_ref().is_some_and(|hash| {
            hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }) {
            return Err("Expected a lowercase SHA-256 library fingerprint.".into());
        }
        Ok(())
    }
}

impl Row {
    fn read(path: &Path) -> Result<Self> {
        Self::parse(&load(path, 32)?)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let input::Unique(mut value) = json_input(bytes)?;
        crate::density::expand(&mut value)?;
        let mut plan: Plan = serde_json::from_value(value).map_err(|e| e.to_string())?;
        plan.validate()?;
        let (instances, gaps) = placement::place(&plan)?;
        geometry::draw(&mut plan)?;
        Ok(Self {
            plan,
            hash: digest(bytes),
            instances,
            gaps,
        })
    }

    fn report(&self) -> Value {
        let p = &self.plan;
        let mut counts = BTreeMap::from([
            ("active", 0usize),
            ("tap", 0),
            ("endcap_left", 0),
            ("endcap_right", 0),
            ("filler", 0),
        ]);
        for i in &self.instances {
            *counts.entry(i.role).or_insert(0usize) += 1;
        }
        json!({
            "schema":"siliconforge.row-report.v1","stage":"planned","tool_version":env!("CARGO_PKG_VERSION"),
            "plan_sha256":self.hash,"top":p.top,"die":p.die,"origin":p.origin,
            "width":p.width,"height":p.height,"site_width":p.site_width,"orient":p.orient,
            "dbu_per_micron":p.dbu_per_micron,"instances":self.instances,"counts":counts,
            "gaps":self.gaps,"boxes":p.boxes,"labels":p.labels,"rails":p.rails.len(),
            "ports":p.ports.len() + p.rails.len(),"library_verified":false,
            "rails_requiring_master_checks":p.rails.iter().filter(|r| r.check_masters).map(|r| &r.net).collect::<Vec<_>>(),
            "verification":{"drc":"NOT_RUN","lvs":"NOT_RUN"},"release_allowed":false
        })
    }

    fn stream(self) -> Assembly {
        let p = self.plan;
        Assembly {
            top: p.top,
            die: p.die,
            dbu_per_micron: p.dbu_per_micron,
            instances: self
                .instances
                .into_iter()
                .map(|i| Placed {
                    name: i.name,
                    master: i.master,
                    x: i.x,
                    y: i.y,
                    width: i.width,
                    height: i.height,
                    orient: i.orient,
                })
                .collect(),
            boxes: p
                .boxes
                .into_iter()
                .map(|b| StreamBox {
                    layer: b.layer[0],
                    datatype: b.layer[1],
                    rect: b.rect,
                })
                .collect(),
            labels: p
                .labels
                .into_iter()
                .map(|l| StreamLabel {
                    layer: l.layer[0],
                    texttype: l.layer[1],
                    x: l.at[0],
                    y: l.at[1],
                    text: l.text,
                })
                .collect(),
        }
    }
}

/// Return every lower-left site, wire and label in global DBU without opening a
/// library or writing files. Gaps are half-open [left, right) X intervals.
pub fn preview(plan: &Path) -> Result<Value> {
    Ok(Row::read(plan)?.report())
}

/// Link original GDS master subtrees to the planned top. Layer identities and
/// supply names are explicit input. Electrical verification remains separate.
pub fn assemble(plan: &Path, library: &Path, output: &Path) -> Result<Value> {
    let (bytes, report) = link(Row::read(plan)?, load(library, 512)?)?;
    let mut file =
        File::create_new(output).map_err(|e| format!("Select a new row GDS file. {e}"))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(report)
}

fn link(row: Row, raw: Vec<u8>) -> Result<(Vec<u8>, Value)> {
    let hash = digest(&raw);
    if row
        .plan
        .library_sha256
        .as_ref()
        .is_some_and(|expected| *expected != hash)
    {
        return Err("GDS library fingerprint mismatch.".into());
    }
    let doc = sf_gds::decode(&raw).map_err(|e| e.to_string())?;
    drop(raw);
    geometry::check_rails(&row, &doc)?;
    let mut report = row.report();
    let top = CellId(row.plan.top.clone());
    let assembled = sf_gds::assemble(doc, row.stream())?;
    let bytes = assembled.encode();
    let bounds = assembled.summaries()[&top]
        .bbox
        .ok_or("Empty assembled row.")?;
    report["stage"] = json!("assembled");
    report["library_verified"] = json!(true);
    report["library_sha256"] = json!(hash);
    report["layout_sha256"] = json!(digest(&bytes));
    report["bytes"] = json!(bytes.len());
    report["cells"] = json!(assembled.layout().cells.len());
    report["bbox_dbu"] = json!([bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y]);
    Ok((bytes, report))
}
