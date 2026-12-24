//! Normalized NLDM lookup tables. The first axis is input or constrained-pin slew.
//! The second axis is output capacitance or related-clock slew.
use super::{Map, Result};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Library {
    schema: String,
    pub corner: String,
    pub synthetic: bool,
    pub nominal_c: Option<f64>,
    pub nominal_v: Option<f64>,
    pub source_sha256: Option<String>,
    pub wire_ff_per_um: f64,
    pub cells: Map<Cell>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cell {
    pub kind: String,
    pub inputs: Map<f64>,
    pub output: String,
    pub max_ff: f64,
    pub max_ps: Map<f64>,
    pub arcs: Vec<Arc>,
    pub data: Option<String>,
    pub clock: Option<String>,
    pub setup: Option<[Table; 2]>,
    pub hold: Option<[Table; 2]>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arc {
    pub related: String,
    pub sense: String,
    pub when: String,
    pub rise: Option<Edge>,
    pub fall: Option<Edge>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edge {
    pub delay: Table,
    pub transition: Table,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Table {
    x: Vec<f64>,
    y: Vec<f64>,
    values: Vec<f64>,
}

#[derive(Default)]
pub(super) struct Stats {
    pub clamped: usize,
    pub lookups: usize,
    pub caps: Map<Limit>,
    pub slews: Map<Limit>,
    pub clamps: Map<Clamp>,
}
#[derive(serde::Serialize)]
pub(super) struct Clamp {
    id: String,
    net: String,
    axis: &'static str,
    side: &'static str,
    limit: f64,
    value: f64,
    hits: usize,
}
#[derive(serde::Serialize)]
pub(super) struct Limit {
    pub net: String,
    pub value: f64,
    pub limit: f64,
}
impl Stats {
    pub fn slew(&mut self, id: String, net: &str, slew: f64, max: f64) {
        if slew > max && self.slews.get(&id).is_none_or(|v| v.value < slew) {
            self.slews.insert(
                id,
                Limit {
                    net: net.to_owned(),
                    value: slew,
                    limit: max,
                },
            );
        }
    }
}
impl Table {
    fn valid(&self) -> bool {
        [&self.x, &self.y].iter().all(|a| {
            (2..=256).contains(&a.len())
                && a[0] >= 0.
                && a.windows(2).all(|w| w[1] > w[0])
                && a[a.len() - 1] < 1e10
        }) && self.values.len() == self.x.len() * self.y.len()
            && self.values.iter().all(|x| x.abs() < 1e10)
    }
    pub fn eval(
        &self,
        x: f64,
        y: f64,
        stats: &mut Stats,
        pins: [(&str, &str, &'static str); 2],
    ) -> f64 {
        let point = |v: &[f64], n: f64| {
            let i = v.partition_point(|x| *x <= n).clamp(1, v.len() - 1) - 1;
            let r = (n - v[i]) / (v[i + 1] - v[i]);
            (i, r.clamp(0., 1.), !(0.0..=1.0).contains(&r))
        };
        let (i, a, m) = point(&self.x, x);
        let (j, b, n) = point(&self.y, y);
        stats.lookups += 1;
        stats.clamped += usize::from(m || n);
        for (clamped, values, value, (id, net, axis)) in
            [(m, &self.x, x, pins[0]), (n, &self.y, y, pins[1])]
        {
            if clamped {
                let low = value < values[0];
                let side = if low { "below" } else { "above" };
                let limit = if low {
                    values[0]
                } else {
                    values[values.len() - 1]
                };
                let c = stats
                    .clamps
                    .entry(format!("{id} {axis} {side} {limit}"))
                    .or_insert_with(|| Clamp {
                        id: id.to_owned(),
                        net: net.to_owned(),
                        axis,
                        side,
                        limit,
                        value,
                        hits: 0,
                    });
                c.hits += 1;
                c.value = if low {
                    c.value.min(value)
                } else {
                    c.value.max(value)
                };
            }
        }
        let val = |r: usize| {
            self.values[r * self.y.len() + j] * (1. - b) + self.values[r * self.y.len() + j + 1] * b
        };
        val(i) * (1. - a) + val(i + 1) * a
    }
}
impl Library {
    pub fn validate(&self) -> Result<()> {
        if self.schema != "siliconforge.nldm.v1"
            || self.cells.is_empty()
            || self.corner.is_empty()
            || !(0.0..=100.).contains(&self.wire_ff_per_um)
            || (!self.synthetic
                && (!self
                    .source_sha256
                    .as_ref()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    || self.nominal_c.is_none()
                    || !self.nominal_v.is_some_and(|v| v > 0.)))
        {
            return Err("Invalid NLDM units, source or corner".into());
        }
        for (name, c) in &self.cells {
            let reg = c.kind == "DFF";
            let valid_ff = match (&c.clock, &c.data, &c.setup, &c.hold) {
                (Some(k), Some(d), Some(s), Some(h)) => {
                    reg && k != d
                        && c.inputs.len() == 2
                        && c.inputs.contains_key(k)
                        && c.inputs.contains_key(d)
                        && s.iter().chain(h).all(Table::valid)
                }
                (None, None, None, None) => !reg,
                _ => false,
            };
            if !valid_ff
                || (c.kind == "INV"
                    && (c.inputs.len() != 1
                        || c.arcs.iter().any(|arc| arc.sense != "negative_unate")))
                || c.inputs.is_empty()
                || c.inputs.contains_key(&c.output)
                || !(0.0..1e10).contains(&c.max_ff)
                || c.inputs.values().any(|v| !(0.0..1e10).contains(v))
                || c.inputs
                    .keys()
                    .chain([&c.output])
                    .any(|p| !c.max_ps.get(p).is_some_and(|t| *t > 0.))
                || c.arcs.is_empty()
                || c.arcs.len() > 128
            {
                return Err(format!("Invalid pin data or constraints for {name}"));
            }
            for p in c.inputs.keys().filter(|p| Some(*p) != c.data.as_ref()) {
                if !c.arcs.iter().any(|a| a.related == *p && a.rise.is_some())
                    || !c.arcs.iter().any(|a| a.related == *p && a.fall.is_some())
                {
                    return Err(format!("Missing transition for {name}/{p}"));
                }
            }
            for a in &c.arcs {
                if !c.inputs.contains_key(&a.related)
                    || reg && Some(&a.related) != c.clock.as_ref()
                    || !matches!(
                        a.sense.as_str(),
                        "positive_unate" | "negative_unate" | "non_unate"
                    )
                    || a.rise.is_none() && a.fall.is_none()
                    || a.rise.iter().chain(&a.fall).any(|e| {
                        !e.delay.valid()
                            || !e.transition.valid()
                            || e.transition.values.iter().any(|v| *v <= 0.)
                    })
                {
                    return Err(format!("Missing or invalid timing table for {name}"));
                }
            }
        }
        Ok(())
    }
}
