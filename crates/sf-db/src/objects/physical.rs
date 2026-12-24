use super::{BTreeMap, BTreeSet, Deserialize, Graph, Result, Value, hash, json, logic::Mapped};

type Point = [i32; 2];
type Rect = [i32; 4];
type Layer = [u16; 2];

#[derive(Deserialize)]
struct Build<'a> {
    schema: &'a str,
    stage: Option<&'a str>,
    top: &'a str,
    mapped_sha256: &'a str,
    layout_sha256: Option<&'a str>,
    release_allowed: bool,
    functional: Value,
    #[serde(borrow)]
    input_sha256: BTreeMap<&'a str, &'a str>,
    ports: Vec<&'a str>,
    signals: usize,
    dbu_per_micron: i32,
    die: Rect,
    origin: Point,
    rows: i32,
    row_sites: i32,
    height: i32,
    site: i32,
    counts: BTreeMap<&'a str, usize>,
    geometry: BTreeMap<&'a str, usize>,
    instances: Vec<Placement<'a>>,
    pin_access: Option<Vec<Pin<'a>>>,
    wires: Vec<Wire<'a>>,
    labels: Vec<Label<'a>>,
}
#[derive(Deserialize)]
struct Placement<'a> {
    name: &'a str,
    master: &'a str,
    role: &'a str,
    orient: &'a str,
    row: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}
#[derive(Deserialize)]
struct Pin<'a> {
    instance: &'a str,
    pin: &'a str,
    net: &'a str,
    at: Point,
    layer: Layer,
    column: i32,
}
#[derive(Deserialize)]
struct Wire<'a> {
    net: &'a str,
    layer: Layer,
    kind: &'a str,
    rect: Rect,
}
#[derive(Deserialize)]
struct Label<'a> {
    text: &'a str,
    at: Point,
    layer: Layer,
}

fn within([x, y]: Point, [l, b, r, t]: Rect) -> bool {
    x >= l && x <= r && y >= b && y <= t
}

fn inside([l, b, r, t]: Rect, die: Rect) -> bool {
    l < r && b < t && within([l, b], die) && within([r, t], die)
}

fn plus(x: i32, d: i32) -> Result<i32> {
    x.checked_add(d)
        .ok_or_else(|| "DBU addition overflow".into())
}
fn offset(x: i32, n: i32, width: i32) -> Result<i32> {
    plus(x, n.checked_mul(width).ok_or("Grid overflow")?)
}

pub(super) fn insert(
    graph: &mut Graph,
    logical: &Mapped<'_>,
    build: &Value,
    meta: &mut Value,
) -> Result<()> {
    let b = Build::deserialize(build).map_err(|e| format!("Malformed physical stage: {e}"))?;
    let stage = b.stage.unwrap_or("stream");
    if b.schema != "siliconforge.fabric-result.v1"
        || b.top != logical.top
        || b.release_allowed
        || b.mapped_sha256 != logical.mapped_sha256
        || b.functional != logical.verification
        || ![logical.rtl_sha256, logical.map_sha256]
            .iter()
            .all(|s| b.input_sha256.values().any(|h| h == s))
        || b.ports != logical.ports
        || graph.counts["net"] != b.signals
        || !matches!(stage, "place" | "route" | "stream")
        || (stage == "stream") != b.layout_sha256.is_some()
        || b.layout_sha256.is_some_and(|h| !hash(h))
        || (b.stage.is_some() && b.pin_access.is_none())
        || (stage == "place") != b.wires.is_empty()
        || (stage == "place") != b.labels.is_empty()
        || !(1..=1_000_000).contains(&b.dbu_per_micron)
        || !inside(b.die, b.die)
        || !(2..=1024).contains(&b.rows)
        || b.row_sites <= 0
        || b.site <= 0
        || b.height <= 0
        || !(1..=850_000).contains(&b.instances.len())
        || b.wires.len() > 750_000
    {
        return Err("Physical stage is incomplete or conflicts with the mapped design".into());
    }
    let top = format!("cell:{}", b.top);
    graph.node(&top)?["bbox"] = json!(b.die);
    let placed = b.place(graph, &top)?;
    b.pins(graph, &placed)?;
    if stage != "place" {
        b.routes(graph, &top)?;
    } else if !b.geometry.is_empty() {
        return Err("Unexpected route counts at placement".into());
    }
    meta["dbu_per_micron"] = json!(b.dbu_per_micron);
    meta["stage"] = json!(stage);
    meta["die"] = json!(b.die);
    meta["layout_sha256"] = json!(b.layout_sha256);
    Ok(())
}

impl Build<'_> {
    fn place(&self, g: &mut Graph, top: &str) -> Result<BTreeMap<&str, Rect>> {
        let mut placed = BTreeMap::new();
        let mut rows: BTreeMap<i32, Vec<(i32, i32)>> = BTreeMap::new();
        let mut counts = BTreeMap::new();
        let active = g.counts["inst"];
        let [left, bottom] = self.origin;
        let right = offset(left, self.row_sites, self.site)?;
        for p in &self.instances {
            // v1 assigns the bottom boundary source row=0 like the first
            // active row. Its y is one row lower and its actual DB ID is -1.
            let boundary = matches!(p.role, "corner" | "boundary");
            let row = if boundary && p.row == 0 { -1 } else { p.row };
            let y = offset(bottom, row, self.height)?;
            let bbox = [p.x, p.y, plus(p.x, p.width)?, plus(p.y, p.height)?];
            if p.master == self.top
                || !inside(bbox, self.die)
                || y != p.y
                || p.height != self.height
                || p.x < left
                || bbox[2] > right
                || p.width % self.site != 0
                || (i64::from(p.x) - i64::from(left)) % i64::from(self.site) != 0
                || (if boundary {
                    p.row != 0 && p.row != self.rows
                } else {
                    !(0..self.rows).contains(&row)
                })
                || p.orient != if row % 2 == 0 { "N" } else { "FS" }
                || placed.insert(p.name, bbox).is_some()
            {
                return Err(format!("Invalid or duplicate placement {}", p.name));
            }
            *counts.entry(p.role).or_insert(0usize) += 1;
            let row_id = format!("row:{row}");
            let spans = rows.entry(row).or_default();
            if spans.is_empty() {
                let role = if boundary { "boundary" } else { "core" };
                g.add(
                    "row",
                    &row.to_string(),
                    json!({"row":row,"role":role,"orient":p.orient,
                      "bbox":[left,y,right,bbox[3]],"site":self.site,"row_sites":self.row_sites}),
                )?;
                g.link(top, &row_id)?;
            }
            spans.push((p.x, bbox[2]));
            let cell = format!("cell:{}", p.master);
            if !g.nodes.contains_key(&cell) {
                g.add("cell", p.master, json!({"role":"master"}))?;
            }
            let master = g.node(&cell)?;
            if !master["width"].is_null() && master["width"] != p.width {
                return Err("Inconsistent physical master width".into());
            }
            master["width"] = json!(p.width);
            master["height"] = json!(p.height);
            let id = format!("inst:{}", p.name);
            if p.role == "active" {
                if g.node(&id)?["master"] != p.master {
                    return Err(format!("Mapped master changed on {}", p.name));
                }
            } else {
                if !boundary && !matches!(p.role, "left" | "right" | "filler" | "tap") {
                    return Err("Unexpected placement role".into());
                }
                g.add("inst", p.name, json!({"role":p.role,"master":p.master}))?;
                g.link(top, &id)?;
                g.link(&cell, &id)?;
            }
            g.link(&row_id, &id)?;
            let inst = g.node(&id)?;
            inst["row"] = json!(row);
            inst["orient"] = json!(p.orient);
            inst["bbox"] = json!(bbox);
        }
        if counts != self.counts
            || counts.get("active") != Some(&active)
            || (0..self.rows).any(|r| !rows.contains_key(&r))
            || rows.contains_key(&-1) != rows.contains_key(&self.rows)
        {
            return Err("Missing instances or inconsistent placement totals".into());
        }
        for (row, mut spans) in rows {
            spans.sort_unstable();
            if spans.windows(2).any(|p| p[0].1 != p[1].0)
                || ((0..self.rows).contains(&row)
                    && (spans[0].0 != left || spans[spans.len() - 1].1 != right))
            {
                return Err(format!("Gap or overlapping interval in row {row}"));
            }
        }
        Ok(placed)
    }

    fn pins(&self, g: &mut Graph, placed: &BTreeMap<&str, Rect>) -> Result<()> {
        let Some(pins) = &self.pin_access else {
            return Ok(());
        }; // Legacy build.json has no access list.
        if pins.len() != g.counts["pin"] {
            return Err("Missing physical pin access points".into());
        }
        let mut columns = BTreeSet::new();
        for p in pins {
            let id = format!("pin:{}/{}", p.instance, p.pin);
            let node = g.node(&id)?;
            if node["instance"] != p.instance
                || node["net"] != p.net
                || !node["at"].is_null()
                || !placed.get(p.instance).is_some_and(|r| within(p.at, *r))
                || !columns.insert((p.net, p.column))
                || !within([p.column, p.at[1]], self.die)
            {
                return Err(format!("Mismatched pin access {id}"));
            }
            node["at"] = json!(p.at);
            node["column"] = json!(p.column);
            node["layer"] = json!(p.layer);
            layer(g, &id, p.layer)?;
        }
        Ok(())
    }
}

fn layer(g: &mut Graph, object: &str, key: Layer) -> Result<()> {
    let name = format!("{}/{}", key[0], key[1]);
    let id = format!("layer:{name}");
    if !g.nodes.contains_key(&id) {
        g.add("layer", &name, json!({"layer":key}))?;
    }
    g.link(&id, object)
}

impl Build<'_> {
    fn routes(&self, g: &mut Graph, top: &str) -> Result<()> {
        // Rails and body terminals are explicit in the fabric export.
        // Never fabricate an implicit pin for a library cell from its bbox.
        let mut power = BTreeMap::new();
        for w in self
            .wires
            .iter()
            .filter(|w| matches!(w.kind, "ring" | "body"))
        {
            if let Some(role) = power.insert(w.net, w.kind) {
                if role != w.kind {
                    return Err("Mixed body and ring net".into());
                }
            } else {
                let net = g.add("net", w.net, json!({"role":w.kind}))?;
                let port = g.add("port", w.net, json!({"role":w.kind,"net":w.net}))?;
                g.link(top, &port)?;
                g.link(top, &net)?;
                g.link(&net, &port)?;
            }
        }
        let ports = self
            .ports
            .iter()
            .copied()
            .chain(power.keys().copied())
            .collect::<BTreeSet<_>>();
        if power.values().filter(|&&r| r == "ring").count() != 2 || self.labels.len() != ports.len()
        {
            return Err("Missing supply or label count mismatch".into());
        }
        let mut labels = BTreeMap::new();
        for l in &self.labels {
            if !ports.contains(l.text)
                || labels.insert(l.text, l.at).is_some()
                || !within(l.at, self.die)
            {
                return Err("Unknown or repeated physical port".into());
            }
            let port = format!("port:{}", l.text);
            let node = g.node(&port)?;
            node["at"] = json!(l.at);
            node["layer"] = json!(l.layer);
            layer(g, &port, l.layer)?;
        }
        let mut counts = BTreeMap::new();
        let mut trunks = BTreeMap::new();
        let mut escapes = BTreeMap::new();
        let mut columns = BTreeMap::new();
        if let Some(pins) = &self.pin_access {
            for p in pins {
                columns.insert((p.net, p.column), p);
            }
        }
        let mut spans: BTreeMap<i32, Vec<(i32, i32)>> = BTreeMap::new();
        for w in &self.wires {
            let [x, y, r, t] = w.rect;
            let layer_name = format!("{}/{}", w.layer[0], w.layer[1]);
            let role = power.get(w.net).copied();
            if !inside(w.rect, self.die)
                || w.net.is_empty() != matches!(w.kind, "outline" | "dummy")
            {
                return Err("Route lacks an owner or valid geometry".into());
            }
            let kind = match w.kind {
                "via" => "via",
                "ring" | "stripe" | "rail_access" if role == Some("ring") => "wire",
                "body" if role == Some("body") => "wire",
                "escape" | "access" | "trunk" if role.is_none() => "wire",
                "dummy" => "shape",
                "outline" if w.rect == self.die => "shape",
                _ => return Err("Invalid route kind or supply assignment".into()),
            };
            let id = g.add(
                kind,
                &format!("{layer_name}@{x},{y},{r},{t}"),
                json!({
                    "role":w.kind,"net":w.net,"bbox":w.rect,"layer":w.layer
                }),
            )?;
            layer(g, &id, w.layer)?;
            if !w.net.is_empty() {
                g.link(&id, &format!("net:{}", w.net))?;
            }
            if matches!(w.kind, "trunk" | "ring" | "body")
                && labels.get(w.net).is_some_and(|at| within(*at, w.rect))
            {
                labels.remove(w.net);
            }
            if w.kind == "trunk" && trunks.insert(w.net, w.rect).is_some() {
                return Err("Duplicate signal trunk".into());
            }
            if w.kind == "escape" {
                *escapes.entry(w.net).or_insert(0usize) += 1;
                if self.pin_access.is_some() {
                    let center = i32::midpoint(x, r);
                    spans.entry(center).or_default().push((y, t));
                    let p = columns
                        .remove(&(w.net, center))
                        .ok_or("Escape has no unique pin column")?;
                    if p.net != w.net || !within([center, p.at[1]], w.rect) {
                        return Err("Escape conflicts with the pin it serves".into());
                    }
                    g.link(&id, &format!("pin:{}/{}", p.instance, p.pin))?;
                }
            }
            *counts.entry(w.kind).or_insert(0usize) += 1;
        }
        // Disjoint vertical intervals may share a column in separate routing panels.
        for intervals in spans.values_mut() {
            intervals.sort_unstable();
            if intervals.windows(2).any(|s| s[0].1 >= s[1].0) {
                return Err("Overlapping escape intervals on a shared column".into());
            }
        }
        if !labels.is_empty()
            || counts != self.geometry
            || trunks.len() != self.signals
            || !columns.is_empty()
            || trunks.keys().any(|n| {
                let net = &g.nodes[&format!("net:{n}")];
                escapes.get(n).copied() != net["pin_count"].as_u64().map(|v| v as usize)
            })
        {
            return Err("Signal routes, port anchors or geometry totals differ".into());
        }
        self.check_junctions(&trunks)
    }

    // v1 places a cut at each column endpoint. Match its actual center
    // and owner, even when the total cut count still matches. Manufacturing
    // enclosure and cut layer rules remain the process checker's job.
    fn check_junctions(&self, trunks: &BTreeMap<&str, Rect>) -> Result<()> {
        let mut cuts = BTreeSet::new();
        for w in self.wires.iter().filter(|w| w.kind == "via") {
            let [x, y, r, t] = w.rect;
            if (x ^ r) & 1 != 0 || (y ^ t) & 1 != 0 {
                return Err("Cut center off the DBU grid".into());
            }
            cuts.insert((w.net, i32::midpoint(x, r), i32::midpoint(y, t)));
        }
        for w in self.wires.iter().filter(|w| w.kind == "escape") {
            let trunk = *trunks.get(w.net).ok_or("Unbound escape column")?;
            let x = i32::midpoint(w.rect[0], w.rect[2]);
            let y = i32::midpoint(trunk[1], trunk[3]);
            if !within([x, y], trunk) || !within([x, y], w.rect) || !cuts.contains(&(w.net, x, y)) {
                return Err(format!("Missing trunk junction on {}", w.net));
            }
        }
        for p in self.pin_access.iter().flatten() {
            if !cuts.contains(&(p.net, p.column, p.at[1]))
                || !cuts.contains(&(p.net, p.at[0], p.at[1]))
            {
                return Err(format!(
                    "Missing access junction on {}/{}",
                    p.instance, p.pin
                ));
            }
        }
        Ok(())
    }
}
