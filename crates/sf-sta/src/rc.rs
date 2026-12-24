//! Extract a distributed RC tree from one horizontal trunk and its pin drops.
//! Endpoint offsets, contact resistances and wire overhang capacitances are
//! accounted for separately. NLDM pin caps and SDC loads stay out of SPEF.
use super::*;
pub(super) mod spef;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
#[derive(Deserialize)]
pub(super) struct Config {
    // Never read wire adjustments from an untrusted timing library.
    #[serde(skip)]
    pub(super) fill: Option<WireCaps>,
    metals: [i32; 4],
    vias: [i32; 3],
    sheet_ohm: [f64; 3],
    via_ohm: [f64; 3],
    wire_ff_per_um: [f64; 3],
    source_sha256: String,
    capacitance_sha256: String,
    capacitance_source: String,
}
#[derive(Deserialize)]
struct Layout {
    dbu_per_micron: u32,
    pin_access: Vec<Pin>,
    labels: Vec<Label>,
    wires: Vec<Wire>,
}
#[derive(Deserialize)]
struct Pin {
    instance: String,
    pin: String,
    net: String,
    layer: [i32; 2],
    at: [i32; 2],
    column: i32,
}
#[derive(Deserialize)]
struct Label {
    text: String,
    layer: [i32; 2],
    at: [i32; 2],
}
#[derive(Deserialize)]
struct Wire {
    net: String,
    kind: String,
    layer: [i32; 2],
    rect: [i32; 4],
}
#[derive(Default)]
struct Node {
    name: String,
    id: String,
    conn: String,
    cap: f64,
    load: f64,
    near: Vec<(usize, f64)>,
}
#[derive(Default)]
struct Tree {
    nodes: Vec<Node>,
    edges: Vec<(usize, usize, f64)>,
}
impl Tree {
    fn add(&mut self, n: Node) -> usize {
        self.nodes.push(n);
        self.nodes.len() - 1
    }
    fn join(&mut self, i: usize, j: usize, r: f64, c: f64) {
        self.edges.push((i, j, r));
        self.nodes[i].near.push((j, r));
        self.nodes[j].near.push((i, r));
        self.nodes[i].cap += c * 0.5;
        self.nodes[j].cap += c * 0.5;
    }
    fn elmore(&self, driver: usize, delays: &mut Map<f64>) -> Result<()> {
        let mut order = vec![(driver, driver, 0.)];
        let mut cap: Vec<_> = self.nodes.iter().map(|n| n.cap + n.load).collect();
        let mut delay = vec![0.; cap.len()];
        let mut seen = BTreeSet::from([driver]);
        let mut k = 0;
        while k < order.len() {
            let (i, p, _) = order[k];
            k += 1;
            for &(j, r) in &self.nodes[i].near {
                if j == p {
                    continue;
                }
                if !seen.insert(j) {
                    return Err("RC cycle".into());
                }
                order.push((j, i, r));
            }
        }
        if order.len() != cap.len() {
            return Err("Disconnected RC network".into());
        }
        for &(i, p, _) in order[1..].iter().rev() {
            cap[p] += cap[i];
        }
        for &(i, p, r) in &order[1..] {
            delay[i] = delay[p] + r * cap[i] * 1e-3; // ohm * fF -> ps
            let n = &self.nodes[i];
            if !n.id.is_empty() {
                delays.insert(n.id.clone(), delay[i]);
            }
        }
        Ok(())
    }
    fn emit(&self, s: &mut String, net: &str, c: f64) {
        writeln!(s, "*D_NET {net} {c:.10}\n*CONN").unwrap();
        for n in &self.nodes {
            if !n.conn.is_empty() {
                writeln!(s, "{}", n.conn).unwrap()
            }
        }
        s.push_str("*CAP\n");
        for (i, n) in self.nodes.iter().enumerate() {
            writeln!(s, "{} {} {:.10}", i + 1, n.name, n.cap).unwrap()
        }
        s.push_str("*RES\n");
        for (k, &(i, j, r)) in self.edges.iter().enumerate() {
            writeln!(
                s,
                "{} {} {} {:.10}",
                k + 1,
                self.nodes[i].name,
                self.nodes[j].name,
                r
            )
            .unwrap()
        }
        s.push_str("*END\n");
    }
}
impl Config {
    pub fn extract(
        &self,
        d: &Design,
        b: &Value,
        lib: &Library,
        graph: &mut Graph,
        load: f64,
        delays: &mut Map<f64>,
    ) -> Result<(Value, String)> {
        if self
            .sheet_ohm
            .iter()
            .chain(&self.via_ohm)
            .chain(&self.wire_ff_per_um)
            .any(|x| *x <= 0. || *x > 1e6)
            || self.capacitance_source.trim().is_empty()
            || self
                .metals
                .iter()
                .chain(&self.vias)
                .collect::<BTreeSet<_>>()
                .len()
                != 7
            || [&self.source_sha256, &self.capacitance_sha256]
                .iter()
                .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Invalid or untraceable RC parameters".into());
        }
        let valid_id = |id: &str| {
            id.as_bytes()
                .first()
                .is_some_and(|x| x.is_ascii_alphabetic() || *x == b'_')
                && id
                    .bytes()
                    .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'_' | b'$'))
        };
        if !valid_id(&d.top)
            || graph.loads.keys().any(|n| !valid_id(n))
            || d.instances
                .iter()
                .any(|g| !valid_id(&g.name) || g.pins.keys().any(|p| !valid_id(p)))
        {
            return Err("SPEF export supports simple scalar identifiers only".into());
        }
        let layout: Layout =
            Layout::deserialize(b).map_err(|e| format!("Incomplete routed geometry: {e}"))?;
        let dbu = f64::from(layout.dbu_per_micron);
        let mut wires = Map::<Vec<Wire>>::new();
        for w in layout.wires {
            wires.entry(w.net.clone()).or_default().push(w);
        }
        let mut pins = Map::new();
        for p in layout.pin_access {
            let name = format!("pin:{}/{}", p.instance, p.pin);
            if pins.insert(name, p).is_some() {
                return Err("Duplicate pin location".into());
            }
        }
        let mut by_net = Map::<Vec<(&Gate, &String, Pin)>>::new();
        for g in &d.instances {
            for (pin, net) in &g.pins {
                let id = Point::pin(g, pin);
                let p = pins
                    .remove(&id)
                    .filter(|p| &p.net == net)
                    .ok_or_else(|| format!("Incorrect access on {id}"))?;
                by_net.entry(net.clone()).or_default().push((g, pin, p));
            }
        }
        if !pins.is_empty() {
            return Err("Unmatched pin geometry".into());
        }
        let mut spef = format!(
            "*SPEF \"IEEE 1481-1998\"\n*DESIGN \"{}\"\n*DATE \"\"\n*VENDOR \"SiliconForge\"\n*PROGRAM \"sf-sta\"\n*VERSION \"1\"\n*DESIGN_FLOW \"PIN_CAP NONE\"\n*DIVIDER /\n*DELIMITER :\n*BUS_DELIMITER [ ]\n*T_UNIT 1 PS\n*C_UNIT 1 FF\n*R_UNIT 1 OHM\n*L_UNIT 1 HENRY\n*PORTS\n",
            d.top
        );
        for n in &d.inputs {
            writeln!(spef, "{n} I").unwrap();
        }
        for n in &d.outputs {
            writeln!(spef, "{n} O").unwrap();
        }
        let mut remaining = self.fill.clone();
        let mut total_cap = 0.;
        let mut total_res = 0.;
        let mut sections = 0;
        for (net, l) in &mut graph.loads {
            let bad = || format!("Invalid or unsupported RC geometry on {net}");
            let ws = wires.get(net).ok_or_else(bad)?;
            let mut used = BTreeSet::new();
            let mut take = |kind: &str, layer: i32, x: i32, y: i32| -> Result<([i32; 4], f64)> {
                let (i, w) = ws
                    .iter()
                    .enumerate()
                    .find(|(i, w)| {
                        let [a, b, c, d] = w.rect;
                        !used.contains(i)
                            && w.kind == kind
                            && w.layer[0] == layer
                            && a < c
                            && b < d
                            && match kind {
                                "trunk" => true,
                                "via" => a.midpoint(c) == x && b.midpoint(d) == y,
                                "access" => a <= x && x <= c && b.midpoint(d) == y,
                                "escape" => a.midpoint(c) == x && b <= y && y <= d,
                                _ => false,
                            }
                    })
                    .ok_or_else(bad)?;
                used.insert(i);
                let extra = if let Some(caps) = remaining.as_mut().filter(|_| kind != "via") {
                    caps.remove(&(w.net.clone(), w.kind.clone(), w.layer, w.rect))
                        .ok_or_else(|| format!("Unmatched or repeated post-fill wire on {net}"))?
                } else {
                    0.
                };
                Ok((w.rect, extra))
            };
            let ([left, bot, right, top], trunk_ff) = take("trunk", self.metals[3], 0, 0)?;
            let y = bot.midpoint(top);
            let mut tree = Tree::default();
            let mut driver = None;
            let mut taps = BTreeMap::new();
            let input = d.inputs.contains(net);
            let output = d.outputs.contains(net);
            if input || output {
                let mut labels = layout
                    .labels
                    .iter()
                    .filter(|p| p.text == *net && p.layer[0] == self.metals[3]);
                let label = labels.next().filter(|p| p.at[1] == y).ok_or_else(bad)?;
                if labels.next().is_some() {
                    return Err(bad());
                }
                let i = tree.add(Node {
                    name: net.clone(),
                    id: format!("port:{net}"),
                    conn: format!("*P {net} {}", if input { "I" } else { "O" }),
                    load: if output { load } else { 0. },
                    ..Default::default()
                });
                taps.insert(label.at[0], i);
                if input {
                    driver = Some(i);
                }
            }
            for (g, pin, p) in by_net.remove(net).ok_or_else(bad)? {
                let cell = &lib.cells[&g.master];
                let source = pin == &cell.output;
                let name = format!("{}:{pin}", g.name);
                let i = tree.add(Node {
                    id: Point::pin(g, pin),
                    conn: format!("*I {name} {}", if source { "O" } else { "I" }),
                    name,
                    load: cell.inputs.get(pin).copied().unwrap_or_default(),
                    ..Default::default()
                });
                if source {
                    driver = Some(i);
                }
                let [a, b] = p.at;
                let x = p.column;
                let mut r = self.via_ohm[1] + self.via_ohm[2];
                let mut c = 0.;
                if p.layer[0] == self.metals[0] {
                    take("via", self.vias[0], a, b)?;
                    let ([u, v, w, z], access_ff) = take("access", self.metals[1], a, b)?;
                    if x < u || x > w {
                        return Err(bad());
                    }
                    r += self.via_ohm[0]
                        + self.sheet_ohm[0] * f64::from(a.abs_diff(x)) / f64::from(v.abs_diff(z));
                    c += self.wire_ff_per_um[0] * f64::from(u.abs_diff(w)) / dbu + access_ff;
                } else if p.layer[0] != self.metals[1] || a != x {
                    return Err(bad());
                }
                take("via", self.vias[1], x, b)?;
                take("via", self.vias[2], x, y)?;
                let ([u, v, w, z], escape_ff) = take("escape", self.metals[2], x, b)?;
                if y < v || y > z {
                    return Err(bad());
                }
                r += self.sheet_ohm[1] * f64::from(b.abs_diff(y)) / f64::from(u.abs_diff(w));
                c += self.wire_ff_per_um[1] * f64::from(v.abs_diff(z)) / dbu + escape_ff;
                let j = *taps.entry(x).or_insert_with(|| {
                    tree.add(Node {
                        name: format!("{net}:{}", tree.nodes.len() + 1),
                        ..Default::default()
                    })
                });
                tree.join(i, j, r, c);
            }
            if used.len() != ws.len() {
                return Err(bad());
            }
            let mut prev = None;
            let per = self.wire_ff_per_um[2] / dbu + trunk_ff / f64::from(left.abs_diff(right));
            for (x, i) in taps {
                if x < left || x > right {
                    return Err(bad());
                }
                if let Some((px, j)) = prev {
                    let dx = f64::from(x.abs_diff(px));
                    tree.join(
                        j,
                        i,
                        self.sheet_ohm[2] * dx / f64::from(top.abs_diff(bot)),
                        per * dx,
                    );
                } else {
                    tree.nodes[i].cap += per * f64::from(x.abs_diff(left));
                }
                prev = Some((x, i));
            }
            let (x, i) = prev.ok_or_else(bad)?;
            tree.nodes[i].cap += per * f64::from(right.abs_diff(x));
            let cap = tree.nodes.iter().map(|n| n.cap).sum::<f64>();
            l.total_ff = l.pins_ff + cap + if output { load } else { 0. };
            total_cap += cap;
            total_res += tree.edges.iter().map(|e| e.2).sum::<f64>();
            sections += tree.edges.len();
            tree.elmore(driver.ok_or_else(bad)?, delays)?;
            tree.emit(&mut spef, net, cap);
        }
        if remaining.is_some_and(|m| !m.is_empty()) || !total_cap.is_finite() {
            return Err("Unexpected post-fill wire or invalid capacitance".into());
        }
        let wire_um = graph.loads.values().map(|l| l.length_um).sum::<f64>();
        Ok((
            json!({"nets":graph.loads.len(),"sections":sections,"wire_um":wire_um,"total_cap_ff":total_cap,"total_res_ohm":total_res,
        "model":if self.fill.is_some() {"post-fill-pi-elmore"} else {"routed-pi-elmore"},"source_sha256":self.source_sha256,"capacitance_sha256":self.capacitance_sha256,"capacitance_source":self.capacitance_source,
        "spef_sha256":digest(spef.as_bytes())}),
            spef,
        ))
    }
}
