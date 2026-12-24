use super::{BTreeMap, BTreeSet, Counter, Instance, Kind, Map};
use Kind::*;
use std::fmt::Write;

pub(super) struct Builder<'a> {
    pub(super) cells: &'a Map,
    pub(super) instances: Vec<Instance>,
    pub(super) names: BTreeSet<String>,
    pub(super) bit: Option<usize>,
}

impl Builder<'_> {
    fn fresh(&mut self, mut base: String) -> String {
        while !self.names.insert(base.clone()) {
            base.push('_');
        }
        base
    }

    pub(super) fn emit(&mut self, kind: Kind, tag: &str, wires: &[(&str, &str)]) {
        let name = self.fresh(format!("u_{tag}"));
        let cell = &self.cells.cells[&kind];
        let pins = wires
            .iter()
            .map(|&(pin, net)| (cell.pins[pin].clone(), net.to_owned()))
            .collect::<BTreeMap<_, _>>();
        self.instances.push(Instance {
            name,
            master: cell.master.clone(),
            kind,
            bit: self.bit,
            pins,
        });
    }

    fn gate(&mut self, kind: Kind, tag: &str, a: &str, b: &str) -> String {
        let out = self.fresh(format!("sf_{tag}"));
        let mut pins = vec![("A", a), ("Y", out.as_str())];
        if kind != Inv {
            pins.push(("B", b));
        }
        self.emit(kind, tag, &pins);
        out
    }

    pub(super) fn invert(&mut self, tag: &str, a: &str) -> String {
        let kind = if self.cells.cells.contains_key(&Inv) {
            Inv
        } else {
            Nand2
        };
        self.gate(kind, tag, a, a)
    }
    pub(super) fn and(&mut self, tag: &str, a: &str, b: &str) -> String {
        if self.cells.cells.contains_key(&And2) {
            self.gate(And2, tag, a, b)
        } else {
            let n = self.gate(Nand2, &format!("{tag}_n"), a, b);
            self.invert(tag, &n)
        }
    }
    pub(super) fn xor(&mut self, tag: &str, a: &str, b: &str) -> String {
        if self.cells.cells.contains_key(&Xor2) {
            self.gate(Xor2, tag, a, b)
        } else {
            let common = self.gate(Nand2, &format!("{tag}_n"), a, b);
            let l = self.gate(Nand2, &format!("{tag}_l"), a, &common);
            let r = self.gate(Nand2, &format!("{tag}_r"), b, &common);
            self.gate(Nand2, tag, &l, &r)
        }
    }
}

/// For i>0 the carry is the AND of all less-significant Q outputs.
/// Gating each D input with !reset implements a synchronous reset.
pub(super) fn lower(counter: &Counter, map: &Map) -> Vec<Instance> {
    let mut names: BTreeSet<_> = counter.outputs.iter().cloned().collect();
    names.extend([
        counter.clock.clone(),
        counter.reset.clone(),
        counter.top.clone(),
    ]);
    let mut b = Builder {
        cells: map,
        instances: vec![],
        names,
        bit: None,
    };
    let mut enable = b.invert("run", &counter.reset);
    let fanout = map.reset_fanout.unwrap_or(counter.outputs.len());
    let complement = map.cells[&Dff].pins.contains_key("QN");
    let mut carry = counter.outputs[0].clone();
    let prefix = if map.arithmetic == super::Arithmetic::Prefix {
        let mut bits = counter.outputs[..counter.outputs.len() - 1].to_vec();
        let mut id = 0;
        super::prefix_scan(&mut bits, |i, a, c| {
            b.bit = Some(i + 1);
            id += 1;
            b.and(&format!("prefix_{id}"), a, c)
        });
        Some(bits)
    } else {
        None
    };
    for (bit, q) in counter.outputs.iter().enumerate() {
        b.bit = Some(bit);
        if bit > 0 && bit.is_multiple_of(fanout) {
            enable = b.invert(&format!("run_{}", bit / fanout), &counter.reset);
        }
        let qn = complement.then(|| b.fresh(format!("sf_qn{bit}")));
        let sum = if bit == 0 {
            qn.clone().unwrap_or_else(|| b.invert("sum0", q))
        } else {
            // A mapped complementary output must have an actual load.
            let state = if let Some(signal) = &qn {
                b.invert(&format!("state{bit}"), signal)
            } else {
                q.clone()
            };
            let cin = prefix.as_ref().map_or(&carry, |p| &p[bit - 1]);
            let sum = b.xor(&format!("sum{bit}"), &state, cin);
            if prefix.is_none() && bit + 1 < counter.outputs.len() {
                carry = b.and(&format!("carry{}", bit + 1), &state, &carry);
            }
            sum
        };
        let d = b.and(&format!("d{bit}"), &sum, &enable);
        let mut pins = vec![
            ("D", d.as_str()),
            ("CLK", counter.clock.as_str()),
            ("Q", q.as_str()),
        ];
        if let Some(signal) = &qn {
            pins.push(("QN", signal));
        }
        b.emit(Dff, &format!("dff_{bit}"), &pins);
    }
    b.instances
}

pub(super) fn render(
    top: &str,
    inputs: &[String],
    outputs: &[String],
    instances: &[Instance],
    wires: &BTreeSet<String>,
) -> String {
    let mut text = format!(
        "module {top}(input wire {}, output wire {});\n",
        inputs.join(", "),
        outputs.join(", ")
    );
    for wire in wires {
        writeln!(text, "  wire {wire};").unwrap();
    }
    for i in instances {
        let pins = i
            .pins
            .iter()
            .map(|(p, n)| format!(".{p}({n})"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(text, "  {} {} ({});", i.master, i.name, pins).unwrap();
    }
    text.push_str("endmodule\n");
    text
}
