//! Engineering estimate of additional wire capacitance from a checked fill overlay.
//! The pre-fill routed RC tree and its pin loads remain owned by the STA engine.
//! No deck, potential solver, calibrated floating-net reduction or signoff claim.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sf_core::{CellId, Layout, Point, Rect, sha256::digest};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Result<T> = std::result::Result<T, String>;
type Pair = [i32; 2];
type Box2 = [i32; 4];
pub type WireKey = (String, String, [i32; 2], [i32; 4]);

#[derive(Debug)]
pub struct Extraction {
    /// Key fields are (net, kind, layer/datatype, [left,bottom,right,top]).
    pub by_wire: BTreeMap<WireKey, f64>,
    pub by_net: BTreeMap<String, f64>,
    pub report: Value,
}

#[derive(Deserialize)]
struct Build {
    schema: String,
    top: String,
    dbu_per_micron: i32,
    layout_sha256: String,
    die: Box2,
    signals: usize,
    geometry: BTreeMap<String, usize>,
    wires: Vec<Wire>,
    release_allowed: bool,
}
#[derive(Deserialize)]
struct Wire {
    net: String,
    kind: String,
    layer: Pair,
    rect: Box2,
}
#[derive(Deserialize)]
struct Tech {
    schema: String,
    dbu_per_micron: i32,
    metals: [Pair; 4],
    wire: [i32; 3],
}
#[derive(Deserialize)]
struct Model {
    metals: [i32; 4],
    wire_ff_per_um: [f64; 3],
    capacitance_source: String,
    capacitance_sha256: String,
    source_sha256: String,
}
#[derive(Deserialize)]
struct Fill {
    before: String,
    after: String,
    changes: BTreeMap<String, [u64; 3]>,
    release_allowed: bool,
}

struct Pattern {
    level: usize,
    expected: [u64; 3],
    area: u64,
    boxes: Vec<Box2>,
}

fn tag([l, d]: Pair) -> String {
    format!("{l}/{d}")
}
fn pair(l: u16, d: u16) -> Pair {
    [l.into(), d.into()]
}
fn area([l, b, r, t]: Box2) -> u64 {
    u64::from(r.abs_diff(l)) * u64::from(t.abs_diff(b))
}
fn valid_box(r: Box2, die: Box2) -> bool {
    r[0] < r[2]
        && r[1] < r[3]
        && r[0] >= die[0]
        && r[1] >= die[1]
        && r[2] <= die[2]
        && r[3] <= die[3]
}
fn as_box(r: Rect, p: Point) -> Result<Box2> {
    let add = |a: i64, b: i64| {
        a.checked_add(b)
            .and_then(|x| i32::try_from(x).ok())
            .ok_or("GDS placement overflow")
    };
    Ok([
        add(r.min.x, p.x)?,
        add(r.min.y, p.y)?,
        add(r.max.x, p.x)?,
        add(r.max.y, p.y)?,
    ])
}

fn patterns(fill: &Fill, tech: &Tech) -> Result<BTreeMap<Pair, Pattern>> {
    let mut patterns = BTreeMap::new();
    let mut total = 0u64;
    for (name, &expected) in &fill.changes {
        let bad = || format!("Invalid fill evidence for {name}");
        let (a, b) = name.split_once('/').ok_or_else(bad)?;
        let key = [
            a.parse::<u16>().map_err(|_| bad())?.into(),
            b.parse::<u16>().map_err(|_| bad())?.into(),
        ];
        if tag(key) != *name || expected[0] != 0 || expected[1] == 0 || expected[2] == 0 {
            return Err(bad());
        }
        let Some(level) = tech.metals.iter().position(|p| p[0] == key[0]) else {
            continue;
        };
        if tech.metals[level] == key {
            return Err("Fill and routed drawing have the same purpose".into());
        }
        total = total.checked_add(expected[2]).ok_or_else(bad)?;
        if total > 8_000_000 {
            return Err("Metal fill expansion exceeds eight million rectangles".into());
        }
        patterns.insert(
            key,
            Pattern {
                level,
                area: 0,
                expected,
                boxes: vec![],
            },
        );
    }
    for (level, key) in tech.metals.iter().enumerate() {
        if !patterns.values().any(|s| s.level == level) {
            return Err(format!(
                "Missing fill evidence for routed stack layer {}",
                key[0]
            ));
        }
    }
    Ok(patterns)
}

/// Cache reachability so ordinary cell arrays never get flattened.
fn relevant<'a>(
    layout: &'a Layout,
    id: &'a CellId,
    patterns: &BTreeMap<Pair, Pattern>,
    seen: &mut BTreeMap<&'a CellId, bool>,
    depth: usize,
) -> Result<bool> {
    if depth > 64 {
        return Err("Unsupported fill hierarchy depth".into());
    }
    if let Some(&hit) = seen.get(id) {
        return Ok(hit);
    }
    let cell = &layout.cells[id];
    let wanted = |l, d| patterns.contains_key(&pair(l, d));
    if cell.polygons.iter().any(|s| wanted(s.layer, s.datatype))
        || cell.paths.iter().any(|s| wanted(s.layer, s.datatype))
    {
        return Err("Metal fill must be rectangular BOUNDARY geometry".into());
    }
    let mut hit = cell.shapes.iter().any(|s| wanted(s.layer, s.datatype));
    for child in &cell.instances {
        hit |= relevant(layout, &child.target, patterns, seen, depth + 1)?;
    }
    seen.insert(id, hit);
    Ok(hit)
}

struct Flatten<'a> {
    layout: &'a Layout,
    seen: BTreeMap<&'a CellId, bool>,
    die: Box2,
    pairs: BTreeMap<Pair, Pattern>,
    visits: u64,
}
impl Flatten<'_> {
    fn visit(&mut self, id: &CellId, p: Point) -> Result<()> {
        self.visits += 1;
        if self.visits > 10_000_000 {
            return Err("Too many fill occurrences".into());
        }
        let cell = &self.layout.cells[id];
        for s in &cell.shapes {
            if let Some(group) = self.pairs.get_mut(&pair(s.layer, s.datatype)) {
                let r = as_box(s.rect, p)?;
                if !valid_box(r, self.die) || group.boxes.len() as u64 >= group.expected[2] {
                    return Err(format!(
                        "Out-of-die fill or extra shapes on {}/{}",
                        s.layer, s.datatype
                    ));
                }
                group.area = group
                    .area
                    .checked_add(area(r))
                    .ok_or("Fill area overflow")?;
                group.boxes.push(r);
            }
        }
        for child in &cell.instances {
            if !self.seen[&child.target] {
                continue;
            }
            if child.transform.is_some_and(|v| v != Default::default()) {
                return Err("Transformed fill references are unsupported".into());
            }
            let o = child.origin;
            let offset = |x: i64, y: i64| -> Result<Point> {
                Ok(Point {
                    x: p.x
                        .checked_add(o.x)
                        .and_then(|a| a.checked_add(x))
                        .ok_or("X placement overflow")?,
                    y: p.y
                        .checked_add(o.y)
                        .and_then(|a| a.checked_add(y))
                        .ok_or("Y placement overflow")?,
                })
            };
            if let Some(a) = child.array {
                if child.multiplicity() > 8_000_000 {
                    return Err("Oversize fill array".into());
                }
                // GDS endpoints span the full count, in parent coordinates.
                let pitch = |end: Point, n: u16| -> Result<(i64, i64)> {
                    let (x, y, n) = (end.x - o.x, end.y - o.y, i64::from(n));
                    if n <= 0 || x % n != 0 || y % n != 0 {
                        return Err("Fractional fill array pitch".into());
                    }
                    Ok((x / n, y / n))
                };
                let (cx, cy) = pitch(a.column_end, a.columns)?;
                let (rx, ry) = pitch(a.row_end, a.rows)?;
                // Each product is bounded by a difference of two GDS int32s.
                for y in 0..i64::from(a.rows) {
                    for x in 0..i64::from(a.columns) {
                        self.visit(&child.target, offset(cx * x + rx * y, cy * x + ry * y)?)?;
                    }
                }
            } else {
                self.visit(&child.target, offset(0, 0)?)?
            }
        }
        Ok(())
    }
}

// Spatial buckets contain indices, not copies. A pair is visited in its first
// shared bucket so long wires and fill bars are never double-counted.
struct Grid {
    step: i32,
    bins: HashMap<(i32, i32), Vec<usize>>,
    boxes: Vec<Box2>,
    links: u64,
}
impl Grid {
    fn new(step: i32) -> Self {
        Self {
            step,
            bins: HashMap::new(),
            boxes: vec![],
            links: 0,
        }
    }
    fn bounds(&self, r: Box2) -> Result<Box2> {
        let b = r.map(|v| v.div_euclid(self.step));
        let size =
            (u64::from(b[2].abs_diff(b[0])) + 1).checked_mul(u64::from(b[3].abs_diff(b[1])) + 1);
        if size.is_none_or(|n| n > 1_000_000) {
            return Err("Oversized fill-index query".into());
        }
        Ok(b)
    }
    fn visit(&self, query: Box2, mut f: impl FnMut(Box2) -> Result<()>) -> Result<()> {
        let [l, b, r, t] = self.bounds(query)?;
        for x in l..=r {
            for y in b..=t {
                if let Some(ids) = self.bins.get(&(x, y)) {
                    for &i in ids {
                        let rect = self.boxes[i];
                        if rect[2] < query[0]
                            || rect[3] < query[1]
                            || rect[0] > query[2]
                            || rect[1] > query[3]
                            || (x > l && rect[0].div_euclid(self.step) < x)
                            || (y > b && rect[1].div_euclid(self.step) < y)
                        {
                            continue;
                        }
                        f(rect)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn insert(&mut self, rect: Box2) -> Result<()> {
        self.visit(rect, |other| {
            if overlap(rect, other) > 0 {
                return Err("Overlapping fill rectangles on one metal".into());
            }
            Ok(())
        })?;
        let [l, b, r, t] = self.bounds(rect)?;
        let id = self.boxes.len();
        for x in l..=r {
            for y in b..=t {
                self.links += 1;
                if self.links > 24_000_000 {
                    return Err("Fill spatial-index budget exceeded".into());
                }
                self.bins.entry((x, y)).or_default().push(id);
            }
        }
        self.boxes.push(rect);
        Ok(())
    }
}

fn overlap(a: Box2, b: Box2) -> u64 {
    let span = |i: usize| {
        let l = a[i].max(b[i]);
        let h = a[i + 2].min(b[i + 2]);
        if h > l { u64::from(h.abs_diff(l)) } else { 0 }
    };
    span(0) * span(1)
}

// A same-layer ray sees only the closest parallel edge. Interval endpoints
// stay in DBU. Convert the weighted length to physical units only at the end.
fn effective(edges: &mut [(i32, i32, bool)], width: i32) -> f64 {
    edges.sort_unstable();
    let mut active = BTreeMap::<i32, usize>::new();
    let mut prev = 0;
    let mut weighted = 0.;
    for &(x, gap, start) in edges.iter() {
        if let Some((&near, _)) = active.first_key_value() {
            weighted += f64::from(x.abs_diff(prev)) * f64::from(width)
                / (f64::from(width) + f64::from(near));
        }
        if start {
            *active.entry(gap).or_default() += 1;
        } else if let Some(n) = active.get_mut(&gap) {
            *n -= 1;
            if *n == 0 {
                active.remove(&gap);
            }
        }
        prev = x;
    }
    weighted
}

#[derive(Default, Serialize, Clone, Copy)]
struct Stats {
    wires: usize,
    wire_um: f64,
    base_cap_ff: f64,
    side_ff: f64,
    below_ff: f64,
    above_ff: f64,
    delta_ff: f64,
}
impl Stats {
    fn add(&mut self, s: Self) {
        self.wires += s.wires;
        self.wire_um += s.wire_um;
        self.base_cap_ff += s.base_cap_ff;
        self.side_ff += s.side_ff;
        self.below_ff += s.below_ff;
        self.above_ff += s.above_ff;
        self.delta_ff += s.delta_ff;
    }
}
#[derive(Default, Serialize)]
struct Net {
    #[serde(flatten)]
    total: Stats,
    layers: BTreeMap<String, Stats>,
}

const RANGE: i32 = 4;
const FACE_WEIGHT: f64 = 0.25;
const FLOATING_FACTOR: f64 = 0.5;

/// Extract additional grounded capacitance in fF for each routed signal wire.
/// Inputs are the immutable stream build, technology, RC object, checked GDS,
/// and the additive fill report bound to the two streams, respectively.
pub fn extract(
    build: &[u8],
    tech: &[u8],
    rc: &Value,
    checked_gds: &[u8],
    fill_report: &[u8],
) -> Result<Extraction> {
    let b: Build = super::json_input(build)?;
    let t: Tech = super::json_input(tech)?;
    let model = Model::deserialize(rc).map_err(|e| format!("Incomplete RC model: {e}"))?;
    let fill: Fill = super::json_input(fill_report)?;
    let dbu = t.dbu_per_micron;
    if b.schema != "siliconforge.fabric-result.v1"
        || t.schema != "siliconforge.fabric.v1"
        || b.release_allowed
        || fill.release_allowed
        || b.signals == 0
        || !valid_box(b.die, b.die)
        || !(1..=1_000_000).contains(&dbu)
        || b.dbu_per_micron != dbu
        || t.metals.map(|p| p[0]) != model.metals
        || model.metals.into_iter().collect::<BTreeSet<_>>().len() != 4
        || t.wire.iter().any(|&w| w <= 0 || w > dbu * 100)
        || model
            .wire_ff_per_um
            .iter()
            .any(|&f| !f.is_finite() || f <= 0. || f > 1e6)
        || model.capacitance_source.trim().is_empty()
        || [
            &b.layout_sha256,
            &model.source_sha256,
            &model.capacitance_sha256,
        ]
        .iter()
        .any(|h| h.len() != 64 || !h.bytes().all(|v| v.is_ascii_hexdigit()))
    {
        return Err("Invalid route, technology, units or RC provenance".into());
    }
    if checked_gds.is_empty()
        || checked_gds.len() > 512 << 20
        || fill.before != b.layout_sha256
        || fill.after == fill.before
        || fill.after != digest(checked_gds)
    {
        return Err("Fill report does not bind the routed and checked GDS".into());
    }
    let pairs = patterns(&fill, &t)?;
    let doc = sf_gds::decode(checked_gds).map_err(|e| e.to_string())?;
    let id = CellId(b.top.clone());
    if (doc.dbu_m() * 1e6 * f64::from(dbu) - 1.).abs() > 1e-9
        || !doc.summaries().get(&id).is_some_and(|s| s.top)
        || doc.summaries().values().filter(|s| s.top).count() != 1
    {
        return Err("Checked GDS top or DBU mismatch".into());
    }
    let mut seen = BTreeMap::new();
    relevant(doc.layout(), &id, &pairs, &mut seen, 0)?;
    let mut flattened = Flatten {
        layout: doc.layout(),
        seen,
        die: b.die,
        pairs,
        visits: 0,
    };
    flattened.visit(&id, Point { x: 0, y: 0 })?;
    let mut grids = std::array::from_fn(|_| Grid::new(dbu));
    let mut fill_layers = BTreeMap::new();
    for (key, group) in flattened.pairs {
        if group.area != group.expected[1] || group.boxes.len() as u64 != group.expected[2] {
            return Err(format!(
                "Fill geometry disagrees with reported count/area on {}",
                tag(key)
            ));
        }
        fill_layers.insert(
            tag(key),
            json!({"rectangles":group.boxes.len(),"area_dbu2":group.area}),
        );
        for r in group.boxes {
            grids[group.level].insert(r)?;
        }
    }
    // Count all top-level metal rectangles, including power shapes, so a
    // missing signal segment cannot silently disappear from the estimate.
    let mut drawn = BTreeMap::<_, usize>::new();
    for s in &doc.layout().cells[&id].shapes {
        let layer = pair(s.layer, s.datatype);
        if t.metals[1..].contains(&layer) {
            let rect = as_box(s.rect, Point { x: 0, y: 0 })?;
            *drawn.entry((layer, rect)).or_default() += 1;
        }
    }
    let mut geometry = BTreeMap::<String, usize>::new();
    let mut by_wire = BTreeMap::new();
    let mut layers = BTreeMap::<String, Stats>::new();
    let mut nets = BTreeMap::<String, Net>::new();
    let mut total = Stats::default();
    for w in b.wires {
        *geometry.entry(w.kind.clone()).or_default() += 1;
        if t.metals[1..].contains(&w.layer) {
            let count = drawn
                .get_mut(&(w.layer, w.rect))
                .filter(|n| **n > 0)
                .ok_or_else(|| {
                    format!(
                        "Missing checked geometry for {} {} {:?}",
                        w.net, w.kind, w.rect
                    )
                })?;
            *count -= 1;
        }
        let level = match w.kind.as_str() {
            "access" => 1,
            "escape" => 2,
            "trunk" => 3,
            "via" | "body" | "stripe" | "ring" | "rail_access" | "outline" => continue,
            _ => return Err(format!("Unsupported routed wire kind {}", w.kind)),
        };
        if w.net.is_empty() || w.layer != t.metals[level] || !valid_box(w.rect, b.die) {
            return Err(format!(
                "Missing or duplicate checked geometry for {} {} {:?}",
                w.net, w.kind, w.rect
            ));
        }
        let stats = estimate(
            &grids,
            level,
            w.rect,
            t.wire[level - 1],
            dbu,
            model.wire_ff_per_um[level - 1],
        )?;
        let net = nets.entry(w.net.clone()).or_default();
        net.total.add(stats);
        net.layers.entry(tag(w.layer)).or_default().add(stats);
        layers.entry(tag(w.layer)).or_default().add(stats);
        total.add(stats);
        if by_wire
            .insert((w.net, w.kind, w.layer, w.rect), stats.delta_ff)
            .is_some()
        {
            return Err("Duplicate routed signal wire".into());
        }
    }
    if drawn.values().any(|n| *n != 0) || geometry != b.geometry {
        return Err("Routed shape counts differ from the checked GDS or build".into());
    }
    if b.signals != nets.len()
        || nets.values().any(|n| {
            n.layers.get(&tag(t.metals[3])).is_none_or(|s| s.wires != 1)
                || !n.layers.contains_key(&tag(t.metals[2]))
        })
    {
        return Err("Signal count, trunk or escape coverage mismatch".into());
    }
    let by_net = nets
        .iter()
        .map(|(k, s)| (k.clone(), s.total.delta_ff))
        .collect();
    let report = json!({"schema":"siliconforge.postfill-pex.v1","estimated":true,"release_allowed":false,
        "top":b.top,"base_layout_sha256":b.layout_sha256,"checked_sha256":fill.after,
        "fill_report_sha256":digest(fill_report),"build_sha256":digest(build),"tech_sha256":digest(tech),
        "dbu_per_micron":dbu,"model":"floating-fill-exposure-v1",
        "assumptions":{"face_weight":FACE_WEIGHT,"floating_factor":FLOATING_FACTOR,"lateral_range_widths":RANGE,
            "lateral":"nearest parallel edge weighted by width/(width+gap)",
            "vertical":"adjacent-metal projected area divided by drawn wire width",
            "limits":"All additive metal purposes including OPC are exposure proxies. Only the four declared levels are modeled. No via, higher metal, dielectric stack or switching-coupling solution. Not signoff."},
        "rc":rc,"total_delta_ff":total.delta_ff,"base_cap_ff":total.base_cap_ff,
        "net_count":nets.len(),"wire_count":by_wire.len(),"totals":total,
        "fill_layers":fill_layers,"layers":layers,"nets":nets});
    Ok(Extraction {
        by_wire,
        by_net,
        report,
    })
}

fn estimate(
    grids: &[Grid; 4],
    level: usize,
    wire: Box2,
    width: i32,
    dbu: i32,
    rate: f64,
) -> Result<Stats> {
    let axis = usize::from(level == 2);
    let cross = 1 - axis;
    let length = wire[axis].abs_diff(wire[axis + 2]);
    if wire[cross + 2].abs_diff(wire[cross]) != width as u32 {
        return Err("Wire width disagrees with the routed technology".into());
    }
    let reach = width
        .checked_mul(RANGE)
        .ok_or("Interaction range overflow")?;
    let mut query = wire;
    query[cross] = query[cross]
        .checked_sub(reach)
        .ok_or("Fill window underflow")?;
    query[cross + 2] = query[cross + 2]
        .checked_add(reach)
        .ok_or("Fill window overflow")?;
    let mut edges = [Vec::new(), Vec::new()];
    grids[level].visit(query, |r| {
        let start = r[axis].max(wire[axis]);
        let end = r[axis + 2].min(wire[axis + 2]);
        if end <= start {
            return Ok(());
        }
        let (side, gap) = if r[cross + 2] < wire[cross] {
            (0, wire[cross] - r[cross + 2])
        } else if r[cross] > wire[cross + 2] {
            (1, r[cross] - wire[cross + 2])
        } else {
            return Err("Fill touches or overlaps routed metal".into());
        };
        edges[side].extend([(start, gap, true), (end, gap, false)]);
        Ok(())
    })?;
    let vertical = |g: &Grid| -> Result<f64> {
        let mut total = 0u64;
        g.visit(wire, |r| {
            total = total
                .checked_add(overlap(wire, r))
                .ok_or("Projected fill area overflow")?;
            Ok(())
        })?;
        if total > area(wire) {
            return Err("Invalid projected area".into());
        }
        Ok(total as f64 / f64::from(width))
    };
    let scale = rate * FLOATING_FACTOR * FACE_WEIGHT / f64::from(dbu);
    let side_ff = scale * (effective(&mut edges[0], width) + effective(&mut edges[1], width));
    let below_ff = scale * vertical(&grids[level - 1])?;
    let above_ff = if level + 1 < grids.len() {
        scale * vertical(&grids[level + 1])?
    } else {
        0.
    };
    let delta_ff = side_ff + below_ff + above_ff;
    let wire_um = f64::from(length) / f64::from(dbu);
    Ok(Stats {
        wires: 1,
        wire_um,
        base_cap_ff: wire_um * rate,
        side_ff,
        below_ff,
        above_ff,
        delta_ff,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expand_array_in_parent_coordinates_and_reject_fractional_pitch() {
        use sf_core::{Array, Cell, Instance, Shape};
        let source = CellId("tile".into());
        let root = CellId("top".into());
        let expand = |end_x| -> Result<Vec<Box2>> {
            let mut layout = Layout::default();
            let mut tile = Cell::default();
            tile.shapes.push(Shape {
                layer: 5,
                datatype: 7,
                rect: Rect {
                    min: Point { x: 1, y: 2 },
                    max: Point { x: 6, y: 12 },
                },
            });
            layout.cells.insert(source.clone(), tile);
            let mut inst = Instance::new(source.clone(), Point { x: 10, y: 20 });
            inst.array = Some(Array {
                columns: 2,
                rows: 2,
                column_end: Point { x: end_x, y: 20 },
                row_end: Point { x: 10, y: 80 },
            });
            let mut top = Cell::default();
            top.instances.push(inst);
            layout.cells.insert(root.clone(), top);
            let pairs = BTreeMap::from([(
                [5, 7],
                Pattern {
                    level: 0,
                    expected: [0, 200, 4],
                    area: 0,
                    boxes: vec![],
                },
            )]);
            let mut seen = BTreeMap::new();
            assert!(relevant(&layout, &root, &pairs, &mut seen, 0)?);
            let mut f = Flatten {
                layout: &layout,
                seen,
                die: [0, 0, 100, 100],
                pairs,
                visits: 0,
            };
            f.visit(&root, Point { x: 0, y: 0 })?;
            let result = f.pairs.remove(&[5, 7]).unwrap();
            assert_eq!(result.area, 200);
            Ok(result.boxes)
        };
        assert_eq!(
            expand(50).unwrap(),
            [
                [11, 22, 16, 32],
                [31, 22, 36, 32],
                [11, 52, 16, 62],
                [31, 52, 36, 62]
            ]
        );
        assert!(expand(51).is_err());
    }

    #[test]
    fn require_distinct_additive_evidence_on_each_declared_layer() {
        let tech = Tech {
            schema: "siliconforge.fabric.v1".into(),
            dbu_per_micron: 1000,
            metals: [[1, 0], [2, 0], [3, 0], [4, 0]],
            wire: [10, 20, 30],
        };
        let mut fill = Fill {
            before: "a".into(),
            after: "b".into(),
            release_allowed: false,
            changes: (1..=4).map(|l| (format!("{l}/9"), [0, 100, 2])).collect(),
        };
        assert_eq!(patterns(&fill, &tech).unwrap().len(), 4);
        fill.changes.remove("2/9");
        assert!(patterns(&fill, &tech).is_err());
        fill.changes.insert("2/0".into(), [0, 100, 2]);
        assert!(patterns(&fill, &tech).is_err());
        fill.changes.remove("2/0");
        fill.changes.insert("2/9".into(), [50, 100, 2]);
        assert!(patterns(&fill, &tech).is_err());
    }

    #[test]
    fn lateral_shadow_and_projected_area_are_counted_once() {
        let mut g = std::array::from_fn(|_| Grid::new(100));
        g[1].insert([0, 200, 500, 240]).unwrap();
        g[1].insert([0, 300, 1000, 350]).unwrap();
        g[0].insert([100, -20, 800, 150]).unwrap();
        let s = estimate(&g, 1, [0, 0, 1000, 100], 100, 1000, 0.2).unwrap();
        let scale = 0.2 * 0.125 / 1000.;
        assert!((s.side_ff - scale * (250. + 500. / 3.)).abs() < 1e-12);
        assert!((s.below_ff - scale * 700.).abs() < 1e-12);
        assert_eq!(s.above_ff, 0.);
        assert_eq!(s.delta_ff, s.side_ff + s.below_ff);
        assert_eq!(s.base_cap_ff, 0.2);
    }

    #[test]
    fn reject_overlap_shorts_and_invalid_dimensions() {
        let mut g = std::array::from_fn(|_| Grid::new(100));
        g[2].insert([100, 0, 180, 400]).unwrap();
        assert!(g[2].insert([120, 0, 200, 100]).is_err());
        assert!(estimate(&g, 2, [0, 0, 100, 500], 100, 1000, 0.2).is_err());
        assert!(estimate(&g, 2, [0, 0, 90, 500], 100, 1000, 0.2).is_err());
        let s = estimate(&g, 3, [0, 0, 500, 100], 100, 1000, 0.2).unwrap();
        assert!((s.below_ff - 0.002).abs() < 1e-12);
        assert_eq!(s.above_ff, 0.);
        assert!(extract(b"{}", b"{}", &Value::Null, b"", b"{}").is_err());
    }
}
