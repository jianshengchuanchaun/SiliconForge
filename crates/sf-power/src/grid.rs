use super::{
    Model, Result,
    geometry::Grid,
    solver::{self, Branch},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Point = [i64; 2];
type Node = (usize, Point);
#[derive(Default)]
struct Network {
    ids: BTreeMap<Node, usize>,
    nodes: Vec<Node>,
    edges: Vec<Branch>,
    loads: Vec<f64>,
}
impl Network {
    fn node(&mut self, layer: usize, at: Point) -> usize {
        let key = (layer, at);
        *self.ids.entry(key).or_insert_with(|| {
            self.loads.push(0.);
            self.nodes.push(key);
            self.nodes.len() - 1
        })
    }
    fn add(&mut self, a: Node, b: Node, r: f64) {
        let a = self.node(a.0, a.1);
        let b = self.node(b.0, b.1);
        self.edges.push(Branch {
            a,
            b,
            resistance: r,
        });
    }
    fn line(&mut self, l: usize, at: i64, taps: BTreeSet<i64>, m: &Model) {
        let mut last = None;
        for v in taps {
            let point = if l == 2 { [at, v] } else { [v, at] };
            if let Some((u, p)) = last {
                let metal = &m.metal[l];
                let r = metal.sheet_ohm * ((v - u) as f64) / f64::from(metal.width_dbu);
                self.add((l, p), (l, point), r)
            }
            last = Some((v, point))
        }
    }
}

pub(crate) struct Analysis {
    pub summary: Value,
    pub drops: BTreeMap<String, (f64, Point)>,
    pub markers: Vec<Value>,
}

pub(crate) fn analyze_net(name: &str, g: &Grid, m: &Model) -> Result<Analysis> {
    let mut rows = BTreeMap::<i64, BTreeSet<i64>>::new();
    let mut cols = BTreeMap::<i64, BTreeSet<i64>>::new();
    let mut rings = BTreeMap::<i64, BTreeSet<i64>>::new();
    let mut net = Network::default();
    for &[x, y] in &g.contacts {
        rows.entry(y).or_default().insert(x);
        cols.entry(x).or_default().insert(y);
    }
    for &[x, y] in &g.cuts[2] {
        cols.entry(x).or_default().insert(y);
        rings.entry(y).or_default().insert(x);
    }
    let pads = m.sources_dbu.get(name).ok_or("Missing supply points")?;
    let contacts = m.operating_point.as_ref().map(|op| &op.contacts[name]);
    let mut sources = vec![];
    for (i, &xy) in pads.iter().enumerate() {
        let [x, y] = xy.map(i64::from);
        let vertical = contacts.is_some_and(|v| v[i].layer == m.metal[2].layer);
        let (layer, axis, along, intervals, taps) = if vertical {
            (2, x, y, &g.columns, &mut cols)
        } else {
            (3, y, x, &g.rings, &mut rings)
        };
        let &[lo, hi] = intervals
            .get(&axis)
            .ok_or("Source off conductor centerline")?;
        if !(lo..=hi).contains(&along) {
            return Err("Source outside conductor".into());
        }
        taps.entry(axis).or_default().insert(along);
        sources.push(net.node(layer, [x, y]));
    }
    for (inst, &[x, y]) in &g.loads {
        rows.entry(y).or_default().insert(x);
        let i = net.node(0, [x, y]);
        net.loads[i] += m.current_ua[inst] * 1e-3;
    }
    for (k, map) in [(0, rows), (2, cols), (3, rings)] {
        for (at, taps) in map {
            net.line(k, at, taps, m)
        }
    }
    for (k, cuts) in g.cuts.iter().enumerate() {
        for &xy in cuts {
            net.add((k, xy), (k + 1, xy), m.via[k].ohm)
        }
    }
    let die_edges = net.edges.len();
    if let Some(contacts) = contacts {
        // Move each ideal boundary to an independent board-side node. The
        // package and contact carry the same current and can be collapsed.
        for (contact, src) in contacts.iter().zip(&mut sources) {
            let board = net.loads.len();
            net.loads.push(0.);
            net.edges.push(Branch {
                a: board,
                b: *src,
                resistance: contact.contact_ohm + contact.package_ohm,
            });
            *src = board;
        }
    }
    let solved = solver::solve(&net.loads, &sources, &net.edges)?;
    let mut markers = vec![];
    let mut by_layer = BTreeMap::new();
    let mut worst = 0.;
    let mut worst_branch = Value::Null;
    let mut violations = 0;
    for branch in &net.edges[..die_edges] {
        let (l1, point1) = net.nodes[branch.a];
        let (l2, point2) = net.nodes[branch.b];
        let delta = solved.drop_mv[branch.b] - solved.drop_mv[branch.a];
        let current = (delta / branch.resistance).abs();
        let mut record = |kind: &str, level: [u16; 2], limit: f64, role: &str| {
            let ratio = current / limit;
            let entry = by_layer
                .entry(format!("{kind}.{}.{}", level[0], level[1]))
                .or_insert((0usize, 0usize, 0_f64, 0_f64, limit));
            entry.0 += 1;
            entry.2 = entry.2.max(current);
            entry.3 = entry.3.max(ratio);
            if ratio <= 1. && ratio <= worst {
                return;
            }
            let rec = json!({"net":name,"kind":kind,"layer":level,"from_dbu":point1,"to_dbu":point2,
                "role":role,"abs_current_ma":current,"limit_ma":limit,"utilization":ratio});
            if ratio > worst {
                worst = ratio;
                worst_branch = rec.clone()
            }
            if ratio > 1. {
                entry.1 += 1;
                violations += 1;
                markers.push(rec)
            }
        };
        if l1 == l2 {
            let layer = &m.metal[l1];
            record(
                "metal",
                layer.layer,
                layer.max_dc_ma,
                ["rail", "access", "vertical", "ring"][l1],
            );
        } else {
            let layer = &m.via[l1];
            record("via", layer.layer, layer.max_dc_ma, "single_cut");
            if l1 == 0 {
                // Coaxial vias: no in-plane length to charge. Include a separate
                // conservative through-current screen at the shared landing.
                let layer = &m.metal[1];
                record(
                    "landing",
                    layer.layer,
                    layer.max_dc_ma,
                    "through_current_proxy",
                );
            }
        }
    }
    let details=by_layer.into_iter().map(|(key,(count,violations,peak,ratio,limit))|(key,
        json!({"count":count,"violations":violations,"peak_ma":peak,"max_utilization":ratio,"limit_ma":limit})))
        .collect::<BTreeMap<_,_>>();
    let drops = g
        .loads
        .iter()
        .map(|(key, &xy)| (key.clone(), (solved.drop_mv[net.ids[&(0, xy)]], xy)))
        .collect();
    let mut pad_currents = vec![];
    let mut external_uw = 0.;
    let mut over_contacts = 0;
    for (i, (xy, current)) in pads.iter().zip(solved.source_ma).enumerate() {
        let Some(contacts) = contacts else {
            pad_currents.push(json!({"xy_dbu":xy,"current_ma":current}));
            continue;
        };
        let c = &contacts[i];
        let ratio = current.abs() / c.max_dc_ma;
        let dissipation = current * current * (c.contact_ohm + c.package_ohm);
        external_uw += dissipation;
        pad_currents.push(
            json!({"id":c.id,"layer":c.layer,"xy_dbu":xy,"current_ma":current,
            "contact_ohm":c.contact_ohm,"package_ohm":c.package_ohm,
            "contact_drop_mv":current*c.contact_ohm,"package_drop_mv":current*c.package_ohm,
            "dissipation_uw":dissipation,"limit_ma":c.max_dc_ma,"utilization":ratio}),
        );
        if ratio > 1. || ratio > worst {
            let rec = json!({"net":name,"kind":"contact","id":c.id,"layer":c.layer,
                "from_dbu":xy,"to_dbu":xy,"role":"contact_and_package","abs_current_ma":current.abs(),
                "limit_ma":c.max_dc_ma,"utilization":ratio});
            if ratio > worst {
                worst = ratio;
                worst_branch = rec.clone()
            }
            if ratio > 1. {
                over_contacts += 1;
                violations += 1;
                markers.push(rec)
            }
        }
    }
    let peak = solved.drop_mv.iter().copied().fold(0., f64::max);
    let mut summary = json!({"net":name,"nodes":net.loads.len(),"resistors":net.edges.len(),
        "contacts":g.contacts.len(),"rail_count":g.rails.len(),"vertical_columns":g.columns.len(),
        "ring_tracks":g.rings.len(),"sources":pad_currents,"iterations":solved.iterations,
        "relative_kcl_residual":solved.relative_residual,"balance_error_ma":solved.balance_ma,
        "dissipation_uw":solved.dissipation_uw,"max_node_shift_mv":peak,"worst_em":worst_branch,
        "max_em_utilization":worst,"em_violations":violations,"em_by_layer":details});
    if contacts.is_some() {
        summary["contact_violations"] = json!(over_contacts);
        summary["contact_and_package_uw"] = json!(external_uw);
    }
    Ok(Analysis {
        summary,
        drops,
        markers,
    })
}
