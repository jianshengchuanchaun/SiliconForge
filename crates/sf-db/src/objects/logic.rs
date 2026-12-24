use super::{BTreeMap, Deserialize, Graph, Result, Value, hash, json};
use sf_core::sha256::digest;

#[derive(Deserialize)]
pub(super) struct Mapped<'a> {
    schema: &'a str,
    stage: &'a str,
    release_allowed: bool,
    pub top: &'a str,
    clock: Option<&'a str>,
    reset: Option<&'a str>,
    register: Option<&'a str>,
    design_kind: Option<&'a str>,
    width: usize,
    #[serde(borrow)]
    inputs: Vec<&'a str>,
    outputs: Vec<&'a str>,
    pub ports: Vec<&'a str>,
    wires: Vec<&'a str>,
    counts: BTreeMap<&'a str, usize>,
    instances: Vec<Gate<'a>>,
    pub rtl_sha256: &'a str,
    pub map_sha256: &'a str,
    pub mapped_sha256: &'a str,
    mapped_verilog: &'a str,
    pub verification: Value,
}

#[derive(Deserialize)]
struct Gate<'a> {
    name: &'a str,
    master: &'a str,
    kind: &'a str,
    bit: Option<usize>,
    #[serde(borrow)]
    pins: BTreeMap<&'a str, &'a str>,
}

impl Mapped<'_> {
    pub fn insert(&self, graph: &mut Graph) -> Result<()> {
        if self.schema != "siliconforge.synthesis.v1"
            || self.stage != "mapped"
            || self.release_allowed
            || self.verification["status"] != "PASS"
            || !hash(self.rtl_sha256)
            || !hash(self.map_sha256)
            || self.mapped_sha256 != digest(self.mapped_verilog.as_bytes())
            || self.inputs.is_empty()
            || match self.design_kind {
                Some("combinational") => {
                    self.clock.is_some()
                        || self.reset.is_some()
                        || self.register.is_some()
                        || self.instances.iter().any(|g| g.kind == "DFF")
                }
                Some("sequential") => {
                    self.clock.is_none_or(|k| !self.inputs.contains(&k))
                        || self
                            .reset
                            .is_some_and(|k| !self.inputs.contains(&k) || Some(k) == self.clock)
                        || !self.instances.iter().any(|g| g.kind == "DFF")
                }
                _ => {
                    self.inputs.len() != 2
                        || self.clock != Some(self.inputs[0])
                        || self.reset != Some(self.inputs[1])
                        || self.register.is_none()
                }
            }
            || self.outputs.len() != self.width
            || !(1..=1024).contains(&self.width)
            || self
                .ports
                .iter()
                .ne(self.inputs.iter().chain(&self.outputs))
            || !(1..=32_768).contains(&self.instances.len())
            || self.ports.len() + self.wires.len() > 34_816
        {
            return Err("Unbound or inconsistent mapped design".into());
        }
        let top = graph.add(
            "cell",
            self.top,
            json!({"role":"top","register":self.register,"width_bits":self.width}),
        )?;
        for name in self.ports.iter().chain(&self.wires) {
            let net = graph.add("net", name, json!({"role":"signal"}))?;
            graph.link(&top, &net)?;
        }
        for &name in &self.ports {
            let dir = if self.inputs.contains(&name) {
                "input"
            } else {
                "output"
            };
            let port = graph.add("port", name, json!({"direction":dir,"net":name}))?;
            let net = format!("net:{name}");
            graph.link(&port, &top)?;
            graph.link(&port, &net)?;
            graph.node(&net)?["role"] = json!(if Some(name) == self.clock {
                "clock"
            } else if Some(name) == self.reset {
                "reset"
            } else {
                dir
            });
        }
        // This producer has a canonical scalar Verilog format. Verify that
        // the exact pin assignments we index agree with the emitted input
        // to the next stage, even if a stale hash was copied between runs.
        let mut lines = self.mapped_verilog.lines();
        let declaration = format!(
            "module {}(input wire {}, output wire {});",
            self.top,
            self.inputs.join(", "),
            self.outputs.join(", ")
        );
        if lines.next() != Some(declaration.as_str())
            || self
                .wires
                .iter()
                .any(|wire| lines.next() != Some(format!("  wire {wire};").as_str()))
        {
            return Err("Verilog ports or internal nets do not match the object map".into());
        }
        let mut cells = BTreeMap::new();
        let mut counts = BTreeMap::new();
        for g in &self.instances {
            if g.pins.is_empty()
                || g.pins.len() > 32
                || g.bit.is_some_and(|v| v >= self.width)
                || g.name.contains('/')
                || g.master == self.top
            {
                return Err("Bad mapped gate".into());
            }
            let pins = g
                .pins
                .iter()
                .map(|(p, n)| format!(".{p}({n})"))
                .collect::<Vec<_>>()
                .join(", ");
            if lines.next() != Some(format!("  {} {} ({});", g.master, g.name, pins).as_str()) {
                return Err(format!("Mapped Verilog pin mismatch on {}", g.name));
            }
            let signature = (g.kind, g.pins.keys().copied().collect::<Vec<_>>());
            if let Some(previous) = cells.get(g.master) {
                if previous != &signature {
                    return Err("Inconsistent master or pin signature".into());
                }
            } else {
                cells.insert(g.master, signature);
                graph.add("cell", g.master, json!({"role":"master","gate":g.kind}))?;
            }
            *counts.entry(g.kind).or_insert(0usize) += 1;
            let id = graph.add(
                "inst",
                g.name,
                json!({"role":"active","master":g.master,"gate":g.kind,"bit":g.bit}),
            )?;
            graph.link(&id, &top)?;
            graph.link(&id, &format!("cell:{}", g.master))?;
            for (&pin, &name) in &g.pins {
                if pin.is_empty() || pin.contains('/') {
                    return Err("Invalid pin name".into());
                }
                let p = graph.add(
                    "pin",
                    &format!("{}/{pin}", g.name),
                    json!({"instance":g.name,"pin":pin,"net":name}),
                )?;
                graph.link(&p, &id)?;
                graph.link(&p, &format!("net:{name}"))?;
            }
        }
        if lines.next() != Some("endmodule") || lines.next().is_some() || counts != self.counts {
            return Err("Declared gates or module ending do not match".into());
        }
        for name in self.ports.iter().chain(&self.wires) {
            let key = format!("net:{name}");
            let terminals = graph.links[&key]
                .iter()
                .filter(|s| s.starts_with("pin:"))
                .count();
            if terminals < (if self.ports.contains(name) { 1 } else { 2 }) {
                return Err(format!("Dangling logical net {name}"));
            }
            graph.node(&key)?["pin_count"] = json!(terminals);
        }
        Ok(())
    }
}
