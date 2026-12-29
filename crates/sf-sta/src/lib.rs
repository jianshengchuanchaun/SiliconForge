//! NLDM timing estimation with optional per-sink route delays.
mod graph;
pub mod mcmm;
mod model;
mod multi;
mod rc;
mod sdc;
pub use multi::{analyze_after_fill, analyze_corners, analyze_for_hold_eco, analyze_spef};
/// Extra capacitance in fF keyed by (signal, purpose, layer, rectangle in DBU).
pub type WireCaps = std::collections::BTreeMap<(String, String, [i32; 2], [i32; 4]), f64>;

use graph::Graph;
use model::{Library, Stats};
use sdc::Constraints;
use serde::Deserialize;
use serde_json::{Value, json};
use sf_core::sha256::digest;
type Map<T> = std::collections::BTreeMap<String, T>;
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
struct Design {
    top: String,
    mapped_sha256: String,
    clock: Option<String>,
    inputs: Vec<String>,
    outputs: Vec<String>,
    instances: Vec<Gate>,
}
#[derive(Deserialize)]
struct Gate {
    name: String,
    kind: String,
    master: String,
    pins: Map<String>,
}

#[derive(Debug)]
struct Point {
    arrival: f64,
    slew: f64,
    predecessor: Option<usize>,
    id: String,
    net: String,
    edge: usize,
    when: String,
    wire: f64,
    origin: String,
}
impl Point {
    fn pin(g: &Gate, p: &str) -> String {
        format!("pin:{}/{p}", g.name)
    }
}
struct Worst {
    slack: f64,
    required: f64,
    endpoint: String,
    index: usize,
    capture: f64,
}

struct Engine<'a> {
    graph: &'a Graph,
    design: &'a Design,
    lib: &'a Library,
    sdc: &'a Constraints,
    stats: Stats,
    delays: &'a Map<f64>,
    clocks: Vec<f64>,
}
const RISE: usize = 0;
const FALL: usize = 1;
const SETUP: usize = 0;
const HOLD: usize = 1;
const EDGES: [&str; 2] = ["rise", "fall"];

impl Engine<'_> {
    fn delay(&self, id: &str) -> f64 {
        self.delays.get(id).copied().unwrap_or_default()
    }
    fn propagate(
        &mut self,
        mode: usize,
        endpoints_for_eco: bool,
        goals: Option<mcmm::Targets>,
    ) -> Result<Value> {
        let setup = mode == SETUP;
        let mut points = Vec::<Point>::new();
        let mut timing = Map::<[usize; 2]>::new();
        for n in &self.design.inputs {
            let clock = self.graph.clock.as_ref() == Some(n);
            let ids = [RISE, FALL].map(|edge| {
                points.push(Point {
                    arrival: if clock { 0. } else { self.sdc.input[mode] },
                    slew: if clock {
                        self.sdc.clock_slew
                    } else {
                        self.sdc.input_slew
                    },
                    id: format!("port:{n}"),
                    net: n.clone(),
                    edge,
                    when: String::new(),
                    wire: 0.,
                    origin: format!("port:{n}"),
                    predecessor: None,
                });
                points.len() - 1
            });
            timing.insert(n.clone(), ids);
        }
        for &i in &self.graph.order {
            let gate = &self.design.instances[i];
            let cell = &self.lib.cells[&gate.master];
            let out = &gate.pins[&cell.output];
            let load = self.graph.loads[out].total_ff;
            if setup && load > cell.max_ff {
                self.stats.caps.insert(
                    Point::pin(gate, &cell.output),
                    model::Limit {
                        net: out.clone(),
                        value: load,
                        limit: cell.max_ff,
                    },
                );
            }
            let mut ids = [0; 2];
            for edge in [RISE, FALL] {
                let mut best: Option<Point> = None;
                for arc in &cell.arcs {
                    let Some(lut) = (if edge == RISE { &arc.rise } else { &arc.fall }) else {
                        continue;
                    };
                    let source = &gate.pins[&arc.related];
                    for src_edge in [RISE, FALL] {
                        let allowed = if cell.clock.is_some() {
                            src_edge == RISE
                        } else {
                            match arc.sense.as_str() {
                                "positive_unate" => src_edge == edge,
                                "negative_unate" => src_edge != edge,
                                _ => true,
                            }
                        };
                        if !allowed {
                            continue;
                        }
                        let index = timing[source][src_edge];
                        let prev = &points[index];
                        let input = Point::pin(gate, &arc.related);
                        let output = Point::pin(gate, &cell.output);
                        let ids = [
                            (input.as_str(), source.as_str(), "slew_ps"),
                            (output.as_str(), out.as_str(), "load_ff"),
                        ];
                        let wire = self.delay(&input);
                        let transition = broaden(prev.slew, wire);
                        let delay = lut.delay.eval(transition, load, &mut self.stats, ids);
                        let slew = lut.transition.eval(transition, load, &mut self.stats, ids);
                        let arrival = prev.arrival + delay + wire;
                        if !arrival.is_finite() || !slew.is_finite() {
                            return Err("Non-finite NLDM lookup".into());
                        }
                        if best.as_ref().is_none_or(|p| {
                            if setup {
                                arrival > p.arrival
                            } else {
                                arrival < p.arrival
                            }
                        }) {
                            best = Some(Point {
                                wire,
                                origin: if cell.clock.is_some() {
                                    output.clone()
                                } else {
                                    prev.origin.clone()
                                },
                                arrival,
                                slew,
                                predecessor: Some(index),
                                id: Point::pin(gate, &cell.output),
                                net: out.clone(),
                                edge,
                                when: arc.when.clone(),
                            })
                        }
                    }
                }
                let best = best.ok_or_else(|| format!("No timing arc for {out}"))?;
                self.stats
                    .slew(best.id.clone(), out, best.slew, cell.max_ps[&cell.output]);
                ids[edge] = points.len();
                points.push(best);
            }
            timing.insert(out.clone(), ids);
        }
        let mut worst: Option<Worst> = None;
        let mut tns = 0.;
        let mut violations = 0;
        let mut below_target = 0u64;
        let mut endpoints = 0;
        let mut failures = vec![];
        let mut detail = Vec::new();
        let mut evaluate = |id: String,
                            paths: [usize; 2],
                            required: [f64; 2],
                            wire: f64,
                            capture: f64| {
            // Count each endpoint once using the less favorable transition.
            let mut slack = f64::INFINITY;
            let mut selected = 0;
            for edge in [RISE, FALL] {
                let index = paths[edge];
                let r = required[edge];
                let arrival = points[index].arrival + wire;
                let value = if setup { r - arrival } else { arrival - r };
                if value < slack {
                    slack = value;
                    selected = index;
                }
                if worst.as_ref().is_none_or(|w| value < w.slack) {
                    worst = Some(Worst {
                        capture,
                        slack: value,
                        required: r,
                        endpoint: id.clone(),
                        index,
                    });
                }
            }
            endpoints += 1;
            if let Some(goal) = goals {
                // Compare the same unrounded values that are published as WNS.
                let ns = slack * 1e-3;
                let missed = if setup {
                    ns < goal.setup_ns
                } else {
                    ns * 1e3 < goal.hold_ps
                };
                below_target += u64::from(missed);
            }
            if endpoints_for_eco {
                let source = &points[selected];
                detail.push(
                    json!({"id":id,"net":source.net,"driver":source.id,"startpoint":source.origin,
                    "slack_ps":slack,"load_ff":self.graph.loads[&source.net].total_ff}),
                );
            }
            if slack < 0. {
                failures.push(json!({"id":id,"startpoint":points[selected].origin,"slack_ns":slack*1e-3,"arrival_ns":(points[selected].arrival+wire)*1e-3,"capture_ns":capture*1e-3}));
                tns += slack;
                violations += 1;
            }
        };
        for gate in &self.design.instances {
            let c = &self.lib.cells[&gate.master];
            for pin in c.inputs.keys() {
                let slew = timing[&gate.pins[pin]]
                    .iter()
                    .map(|i| broaden(points[*i].slew, self.delay(&Point::pin(gate, pin))))
                    .fold(0., f64::max);
                self.stats
                    .slew(Point::pin(gate, pin), &gate.pins[pin], slew, c.max_ps[pin]);
            }
            if let Some(pin) = &c.data {
                let clk = c.clock.as_ref().ok_or("Missing clock pin")?;
                let clock = &points[timing[&gate.pins[clk]][RISE]];
                let clock_wire = self.delay(&Point::pin(gate, clk));
                let clock_arrival = clock.arrival + clock_wire;
                let wire = self.delay(&Point::pin(gate, pin));
                if setup {
                    self.clocks.push(clock_arrival);
                }
                let paths = timing[&gate.pins[pin]];
                let tables = if setup { &c.setup } else { &c.hold };
                let tables = tables.as_ref().ok_or("Missing constraint table")?;
                let required = [RISE, FALL].map(|edge| {
                    let constraint = tables[edge].eval(
                        broaden(points[paths[edge]].slew, wire),
                        broaden(clock.slew, clock_wire),
                        &mut self.stats,
                        [
                            (&Point::pin(gate, pin), &gate.pins[pin], "data_slew_ps"),
                            (&Point::pin(gate, clk), &gate.pins[clk], "clock_slew_ps"),
                        ],
                    );
                    if setup {
                        self.sdc.period + clock_arrival - constraint - self.sdc.uncertainty[SETUP]
                    } else {
                        clock_arrival + constraint + self.sdc.uncertainty[HOLD]
                    }
                });
                evaluate(Point::pin(gate, pin), paths, required, wire, clock_arrival);
            }
        }
        let r = if setup {
            self.sdc.period - self.sdc.output[SETUP] - self.sdc.uncertainty[SETUP]
        } else {
            -self.sdc.output[HOLD] + self.sdc.uncertainty[HOLD]
        };
        for n in &self.design.outputs {
            evaluate(
                format!("port:{n}"),
                timing[n],
                [r; 2],
                self.delay(&format!("port:{n}")),
                0.,
            )
        }
        let w = worst.ok_or("No endpoints")?;
        let mut path = Vec::new();
        let mut next = Some(w.index);
        while let Some(i) = next {
            let p = &points[i];
            let load = &self.graph.loads[&p.net];
            let prev = p.predecessor.map_or(0., |j| points[j].arrival);
            path.push(
                json!({"id":p.id,"edge":EDGES[p.edge],"net":p.net,"arrival_ns":p.arrival*1e-3,
                "increment_ns":(p.arrival-prev)*1e-3,"slew_ns":p.slew*1e-3,"load_ff":load.total_ff,
                "wire_um":load.length_um,"when":p.when,"wire_delay_ns":p.wire*1e-3}),
            );
            next = p.predecessor;
        }
        path.reverse();
        let end = &points[w.index];
        let mut target = path.last().ok_or("Empty path")?.clone();
        target["id"] = json!(w.endpoint);
        let wire = self.delay(&w.endpoint);
        target["increment_ns"] = json!(wire * 1e-3);
        target["wire_delay_ns"] = json!(wire * 1e-3);
        target["arrival_ns"] = json!((end.arrival + wire) * 1e-3);
        target["slew_ns"] = json!(broaden(end.slew, wire) * 1e-3);
        target["when"] = json!("");
        path.push(target);
        let mut report = json!({"wns_ns":w.slack*1e-3,"tns_ns":tns*1e-3,"violations":violations,"endpoints":endpoints,
            "endpoint":w.endpoint,"arrival_ns":(end.arrival+wire)*1e-3,"required_ns":w.required*1e-3,
            "startpoint":end.origin,"capture_ns":w.capture*1e-3,"violating_endpoints":failures,
            "uncertainty_ns":self.sdc.uncertainty[mode]*1e-3,"critical_path":path});
        if endpoints_for_eco {
            report["endpoint_slacks"] = Value::Array(detail);
        }
        if goals.is_some() {
            report["below_target"] = below_target.into();
        }
        Ok(report)
    }
}

/// Estimates setup and hold from a normalized NLDM bundle and a restricted SDC
/// file. No scripts, paths, Tcl expressions or shell commands are executed.
pub fn analyze(synth: &Value, build: &Value, library: &[u8], sdc: &str) -> Result<Value> {
    run(synth, build, library, sdc, None, false, None)
}

fn broaden(slew: f64, tau: f64) -> f64 {
    slew.hypot(tau * std::f64::consts::LN_2 * 2.)
}

#[derive(Clone, Copy)]
enum Parasitics<'a> {
    Route(&'a rc::Config),
    Spef(&'a [u8]),
}

fn run(
    synth: &Value,
    build: &Value,
    library: &[u8],
    sdc: &str,
    rc: Option<Parasitics<'_>>,
    endpoints_for_eco: bool,
    goals: Option<mcmm::Targets>,
) -> Result<Value> {
    if library.len() > 32 * 1024 * 1024 || sdc.len() > 1024 * 1024 {
        return Err("Timing input exceeds budget".into());
    }
    let lib: Library = serde_json::from_slice(library).map_err(|e| format!("Invalid NLDM: {e}"))?;
    lib.validate()?;
    let design: Design =
        Design::deserialize(synth).map_err(|e| format!("Invalid synthesis: {e}"))?;
    let mut graph = Graph::new(&design, build, &lib)?;
    let c = sdc::parse(&design, sdc, graph.clock.as_deref())?;
    for p in &design.outputs {
        graph
            .loads
            .get_mut(p)
            .ok_or("Missing output load")?
            .total_ff += c.load
    }
    let mut delays = Map::new();
    let extraction = match rc {
        Some(Parasitics::Route(config)) => {
            let (summary, text) =
                config.extract(&design, build, &lib, &mut graph, c.load, &mut delays)?;
            Some((summary, Some(text)))
        }
        Some(Parasitics::Spef(bytes)) => {
            let summary =
                rc::spef::annotate(bytes, &design, &lib, &mut graph, c.load, &mut delays)?;
            Some((summary, None))
        }
        None => None,
    };
    let mut engine = Engine {
        delays: &delays,
        clocks: vec![],
        graph: &graph,
        design: &design,
        lib: &lib,
        sdc: &c,
        stats: Stats::default(),
    };
    let setup = engine.propagate(SETUP, false, goals)?;
    let hold = engine.propagate(HOLD, endpoints_for_eco, goals)?;
    let stats = engine.stats;
    let status = if stats.clamped + stats.caps.len() + stats.slews.len() > 0 {
        "INCONCLUSIVE"
    } else if setup["violations"] != 0 || hold["violations"] != 0 {
        "FAIL"
    } else {
        "PASS"
    };
    let longest = graph
        .loads
        .iter()
        .max_by(|a, b| a.1.length_um.total_cmp(&b.1.length_um))
        .ok_or("Missing loads")?;
    let wire_um = graph.loads.values().map(|l| l.length_um).sum::<f64>();
    let mut result = json!({
        "schema":"siliconforge.sta.v1","top":design.top,"corner":lib.corner,"period_ns":c.period*1e-3,
        "clock":graph.clock.as_deref().unwrap_or("virtual"),"setup":setup,"hold":hold,
        "status":status,"release_allowed":false,"estimated":true,"synthetic":lib.synthetic,
        "lookups":stats.lookups,"clamped_lookups":stats.clamped,"max_cap_violations":stats.caps.len(),
        "max_slew_violations":stats.slews.len(),"wire_ff_per_um":lib.wire_ff_per_um,
        "overloaded_pins_ff":stats.caps,"slow_pins_ps":stats.slews,
        "clamp_details":stats.clamps.into_values().collect::<Vec<_>>(),
        "nominal_c":lib.nominal_c,"nominal_v":lib.nominal_v,"source_sha256":lib.source_sha256,
        "library_sha256":digest(library),"sdc_sha256":digest(sdc.as_bytes()),"mapped_sha256":design.mapped_sha256,
        "instances":design.instances.len(),"timed_nets":graph.loads.len(),"total_wire_um":wire_um,
        "longest_net":{"name":longest.0,"wire_um":longest.1.length_um,"load_ff":longest.1.total_ff},
        "limitations":[
            "Single corner, ideal primary or virtual clock. No propagated skew, pulse checks, variation, or signoff.",
            "Estimated wire capacitance from summed long dimensions of routed metal boxes including overlaps. No distributed RC, coupling or via capacitance.",
            "Rise/fall graphs retain one arrival and its slew per sense. Conditional arcs are envelope candidates. No Boolean sensitization.",
            "Any clamped lookup or slew/load limit makes the estimate inconclusive. Slack is diagnostic only."
        ]
    });
    if let Some((summary, spef)) = extraction {
        let mut clocks = engine.clocks;
        clocks.sort_by(f64::total_cmp);
        let min = clocks.first().copied().unwrap_or_default() * 1e-3;
        let max = clocks.last().copied().unwrap_or_default() * 1e-3;
        result["clock_tree"] = json!({"sinks":clocks.len(),"latency_min_ns":min,"latency_max_ns":max,"skew_ns":max-min,"corner":lib.corner});
        let mut ports = json!({});
        let mut inputs: Map<_> = design
            .inputs
            .iter()
            .map(|name| (name.clone(), (0.0_f64, 0usize)))
            .collect();
        for gate in &design.instances {
            for (pin, net) in &gate.pins {
                if let Some((delay, fanout)) = inputs.get_mut(net) {
                    *delay = delay.max(delays[&Point::pin(gate, pin)]);
                    *fanout += 1;
                }
            }
        }
        for (input, (worst, fanout)) in &inputs {
            let load = &graph.loads[input];
            ports[input] = json!({"load_ff":load.total_ff,"pin_cap_ff":load.pins_ff,"wire_um":load.length_um,"fanout":fanout,"max_wire_delay_ns":worst*1e-3});
        }
        result["input_loads"] = ports;
        result["wire_ff_per_um"] = json!(summary["total_cap_ff"].as_f64().unwrap() / wire_um);
        result["parasitics"] = summary;
        result["limitations"][0] = json!(
            "Propagated positive-edge clock or virtual clock. No OCV, pulse checks or signoff."
        );
        if let Some(spef) = spef {
            result["limitations"].as_array_mut().unwrap().push(json!("Port delays and slew reference the input pad. External driver resistance is unspecified. The same nominal interconnect model is applied to each library corner."));
            result["spef"] = Value::String(spef);
        } else {
            result["sta_backannotated"] = json!(true);
            result["limitations"].as_array_mut().unwrap().push(json!("Input slew and delay are referenced to the port. External driver resistance is unspecified. RC provenance and corner assignment require separate verification."));
        }
        result["limitations"][1] = if matches!(rc, Some(Parasitics::Spef(_))) {
            json!(
                "SPEF distributed trees with Elmore delay and approximate slew. Mirror-checked coupling is grounded once per victim for diagnostics. No aggressor timing or crosstalk."
            )
        } else if matches!(rc, Some(Parasitics::Route(c)) if c.fill.is_some()) {
            json!(
                "Post-fill engineering estimate. Nominal metal and via resistance, distributed pi sections, extra effective capacitance from fill geometry. No crosstalk, via capacitance or RC corner variation."
            )
        } else {
            json!(
                "Nominal RC on signal routes only, pi sections and Elmore delay. Approximate slew broadening. No coupling or via capacitance."
            )
        };
    }
    Ok(result)
}
