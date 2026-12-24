//! Restricted topology for SiliconForge fabrics. Never infer net identity
//! solely from a layer number, placement row or nearest stripe.
use super::{Layer, Model, Result};
use serde::Deserialize;
use sf_core::CellId;
use sf_gds::{Document, Element};
use std::collections::{BTreeMap, BTreeSet, HashSet};
type XY = [i64; 2];

#[derive(Deserialize)]
pub(crate) struct Build {
    pub schema: String,
    pub top: String,
    pub layout_sha256: String,
    pub project_sha256: String,
    pub dbu_per_micron: u32,
    pub release_allowed: bool,
    pub instances: Vec<Cell>,
    pub wires: Vec<Wire>,
}
#[derive(Deserialize)]
pub(crate) struct Tech {
    pub schema: String,
    pub supply: [String; 2],
    pub metals: [Layer; 4],
    pub vias: [Layer; 3],
    pub dbu_per_micron: u32,
}
#[derive(Deserialize)]
pub(crate) struct Cell {
    pub name: String,
    pub master: String,
    pub role: String,
    pub orient: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
#[derive(Deserialize)]
pub(crate) struct Wire {
    pub net: String,
    pub kind: String,
    pub layer: Layer,
    pub rect: [i32; 4],
}

#[derive(Default)]
pub(crate) struct Grid {
    // rail Y to its electrically continuous X interval
    pub rails: BTreeMap<i64, [i64; 2]>,
    pub columns: BTreeMap<i64, [i64; 2]>,
    pub rings: BTreeMap<i64, [i64; 2]>,
    pub cuts: [BTreeSet<XY>; 3],
    pub contacts: BTreeSet<XY>,
    pub loads: BTreeMap<String, XY>,
}

fn master_rails(doc: &Document, cell: &Cell, tech: &Tech, m: &Model) -> Result<[String; 2]> {
    let master = doc
        .layout()
        .cells
        .get(&CellId(cell.master.clone()))
        .ok_or("Missing GDS cell")?;
    let id = tech.metals[0];
    let h = i64::from(cell.height);
    let w = i64::from(cell.width);
    let mut nets = [String::new(), String::new()];
    for (k, y) in [0, h].into_iter().enumerate() {
        let labels = master
            .texts
            .iter()
            .filter(|t| {
                t.layer == id[0]
                    && t.text_type == m.rail_label_datatype
                    && t.origin.y == y
                    && t.origin.x >= 0
                    && t.origin.x <= w
                    && tech.supply.contains(&t.string)
            })
            .map(|t| t.string.as_str())
            .collect::<BTreeSet<_>>();
        if labels.len() != 1 {
            return Err(format!(
                "Missing or ambiguous GDS rail label on {}",
                cell.master
            ));
        }
        let found = master.shapes.iter().any(|s| {
            let r = s.rect;
            [s.layer, s.datatype] == id
                && r.min.x <= 0
                && r.max.x >= w
                && r.min.y + r.max.y == y * 2
                && r.max.y - r.min.y == i64::from(m.metal[0].width_dbu)
        });
        if !found {
            return Err(format!(
                "GDS master {} lacks the configured full-width rail",
                cell.master
            ));
        }
        nets[k] = labels.first().unwrap().to_string()
    }
    if nets[0] == nets[1] {
        return Err("Master shorts supply and return".into());
    }
    Ok(nets)
}

type Spans = BTreeMap<i64, (usize, Vec<[i64; 2]>)>;
fn join_rails(spans: Spans, grids: &mut [Grid; 2]) -> Result<()> {
    for (y, (net, mut pieces)) in spans {
        pieces.sort_unstable();
        let [left, mut right] = pieces[0];
        for &[lo, hi] in &pieces[1..] {
            if lo > right {
                return Err(format!("Discontinuous cell rail at y={y}"));
            }
            right = right.max(hi);
        }
        grids[net].rails.insert(y, [left, right]);
    }
    Ok(())
}

fn center(a: i64, b: i64) -> Result<i64> {
    if a >= b || (a + b) % 2 != 0 {
        return Err("Non-integral or empty grid segment".into());
    }
    Ok((a + b) / 2)
}

fn trace(g: &mut Grid, w: &Wire, tech: &Tech, m: &Model) -> Result<()> {
    let [xl, yl, xh, yh] = w.rect.map(i64::from);
    let (width, height) = (xh - xl, yh - yl);
    let point = [center(xl, xh)?, center(yl, yh)?];
    if w.kind == "via" {
        let i = tech
            .vias
            .iter()
            .position(|&l| l == w.layer)
            .ok_or("Unmapped supply via")?;
        if width != height || width != i64::from(m.via[i].cut_dbu) || !g.cuts[i].insert(point) {
            return Err("Via dimensions or duplication do not match model".into());
        }
        return Ok(());
    }
    let i = tech
        .metals
        .iter()
        .position(|&l| l == w.layer)
        .ok_or("Unmapped routing metal")?;
    let expected = i64::from(m.metal[i].width_dbu);
    let ok = match (i, w.kind.as_str()) {
        (1, "rail_access") => height == expected && width >= height && g.contacts.insert(point),
        (2, "stripe" | "ring") => {
            width == expected && height > width && g.columns.insert(point[0], [yl, yh]).is_none()
        }
        (3, "ring") => {
            height == expected && width > height && g.rings.insert(point[1], [xl, xh]).is_none()
        }
        _ => false,
    };
    if !ok {
        return Err(format!(
            "Unsupported or duplicate {} segment on {}",
            w.kind, w.net
        ));
    }
    Ok(())
}

fn validate(g: &Grid, m: &Model) -> Result<()> {
    if g.rings.len() != 2
        || g.columns.len() < 3
        || g.cuts[0] != g.contacts
        || g.cuts[1] != g.contacts
        || g.contacts.is_empty()
    {
        return Err("Missing ring, stripe or co-located landing stack".into());
    }
    let mut fed = BTreeSet::new();
    for &[x, y] in &g.contacts {
        let Some(&[lo, hi]) = g.rails.get(&y) else {
            return Err("No GDS rail at landing".into());
        };
        let Some(&[a, b]) = g.columns.get(&x) else {
            return Err("No stripe at landing".into());
        };
        let pad = i64::from(m.via[0].cut_dbu) / 2;
        if x - pad < lo || x + pad > hi || y < a || y > b {
            return Err("Landing outside conductor".into());
        }
        fed.insert(y);
    }
    if fed.len() != g.rails.len() {
        return Err("Disconnected standard-cell rail".into());
    }
    if g.cuts[2].len() != g.columns.len() * 2 {
        return Err("Incomplete ring via topology".into());
    }
    for (&y, &[lo, hi]) in &g.rings {
        for (&x, &[bot, top]) in &g.columns {
            let pad = i64::from(m.via[2].cut_dbu) / 2;
            if x - pad < lo
                || x + pad > hi
                || y - pad < bot
                || y + pad > top
                || !g.cuts[2].contains(&[x, y])
            {
                return Err("Missing connection between ring and stripe".into());
            }
        }
    }
    Ok(())
}

pub(crate) fn extract(b: &Build, t: &Tech, m: &Model, doc: &Document) -> Result<[Grid; 2]> {
    let id = CellId(b.top.clone());
    let top = doc
        .layout()
        .cells
        .get(&id)
        .ok_or("GDS top name mismatched")?;
    if !doc.summaries().get(&id).is_some_and(|s| s.top)
        || (doc.dbu_m() * f64::from(b.dbu_per_micron) * 1e6 - 1.).abs() > 1e-9
        || top.instances.len() != b.instances.len()
        || b.instances.is_empty()
    {
        return Err("GDS hierarchy or units mismatch".into());
    }
    let mut grids = [Grid::default(), Grid::default()];
    let mut cache = BTreeMap::new();
    let mut spans = Spans::new();
    let mut count = 0;
    for (i, (c, s)) in b.instances.iter().zip(&top.instances).enumerate() {
        let x = i64::from(c.x);
        let y = i64::from(c.y);
        let width = i64::from(c.width);
        let height = i64::from(c.height);
        let mirror = match c.orient.as_str() {
            "N" => false,
            "FS" => true,
            _ => return Err("Unsupported cell orientation".into()),
        };
        let tr = s.transform.unwrap_or_default();
        if c.master != s.target.0
            || s.origin.x != x
            || s.origin.y != y + if mirror { height } else { 0 }
            || s.array.is_some()
            || tr.reflected != mirror
            || tr.angle.is_some()
            || tr.magnification.is_some()
            || width <= 0
            || height <= 0
            || width % 2 != 0
            || c.name.is_empty()
            || !doc
                .properties(&id, Element::Instance(i))
                .iter()
                .any(|(k, v)| *k == 61 && *v == c.name)
        {
            return Err(format!(
                "Mismatched or unsupported GDS placement {}",
                c.name
            ));
        }
        let key = (c.master.as_str(), width, height);
        if let std::collections::btree_map::Entry::Vacant(e) = cache.entry(key) {
            e.insert(master_rails(doc, c, t, m)?);
        }
        for (j, net) in cache[&key].iter().enumerate() {
            let line = if (j == 1) ^ mirror { y + height } else { y };
            let k = usize::from(net == &t.supply[1]);
            let pieces = spans.entry(line).or_insert_with(|| (k, Vec::new()));
            if pieces.0 != k {
                return Err("Conflicting labels on shared row rail".into());
            }
            pieces.1.push([x, x + width]);
            if c.role == "active"
                && grids[k]
                    .loads
                    .insert(c.name.clone(), [x + width / 2, line])
                    .is_some()
            {
                return Err("Duplicate logic load".into());
            }
        }
        if c.role == "active" {
            count += 1
        }
    }
    join_rails(spans, &mut grids)?;
    if count == 0 || count != m.current_ua.len() || grids[0].loads.keys().ne(m.current_ua.keys()) {
        return Err("Current table must cover exactly the active instance names".into());
    }
    let mut actual = top
        .shapes
        .iter()
        .map(|s| {
            let r = s.rect;
            ([s.layer, s.datatype], [r.min.x, r.min.y, r.max.x, r.max.y])
        })
        .collect::<HashSet<_>>();
    for w in &b.wires {
        if let Some(k) = t.supply.iter().position(|net| net == &w.net) {
            if !actual.remove(&(w.layer, w.rect.map(i64::from))) {
                return Err("PDN rectangle missing in GDS".into());
            }
            trace(&mut grids[k], w, t, m)?;
        }
    }
    for g in &grids {
        validate(g, m)?
    }
    for (i, (one, two)) in [
        (&grids[0].rails, &grids[1].rails),
        (&grids[0].columns, &grids[1].columns),
        (&grids[0].rings, &grids[1].rings),
    ]
    .into_iter()
    .enumerate()
    {
        let layer = [0, 2, 3][i];
        let width = i64::from(m.metal[layer].width_dbu);
        for &at in one.keys() {
            if two.range(at - width..=at + width).next().is_some() {
                return Err("Supply and return conductors touch".into());
            }
        }
    }
    Ok(grids)
}
