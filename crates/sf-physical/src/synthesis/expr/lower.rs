//! Bit-blast to a shared gate DAG. Fused selectable add/sub uses one carry chain.
use super::*;
use Kind::*;
type Word = Vec<String>;
struct Mapper<'a> {
    builder: mapping::Builder<'a>,
    cache: BTreeMap<(Kind, String, String), String>,
    inputs: &'a [String],
    signals: Vec<Word>,
}

impl Mapper<'_> {
    fn gate(&mut self, kind: Kind, a: &str, b: &str) -> String {
        let (a, b) = if kind != Inv && a > b { (b, a) } else { (a, b) };
        match (kind, a, b) {
            (Inv, "0", _) => "1".into(),
            (Inv, "1", _) => "0".into(),
            (And2, "0", _) => "0".into(),
            (And2, "1", _) | (Xor2, "0", _) => b.into(),
            (Xor2, "1", _) => self.gate(Inv, b, ""),
            (And2, x, y) if x == y => x.into(),
            (Xor2, x, y) if x == y => "0".into(),
            _ => {
                let key = (kind, a.to_owned(), b.to_owned());
                if let Some(n) = self.cache.get(&key) {
                    return n.clone();
                }
                let tag = format!("expr_{}", self.cache.len());
                let y = match kind {
                    Inv => self.builder.invert(&tag, a),
                    And2 => self.builder.and(&tag, a, b),
                    Xor2 => self.builder.xor(&tag, a, b),
                    _ => unreachable!(),
                };
                self.cache.insert(key, y.clone());
                y
            }
        }
    }
    fn select(&mut self, s: &str, y: &str, n: &str) -> String {
        let delta = self.gate(Xor2, y, n);
        let toggle = self.gate(And2, &delta, s);
        self.gate(Xor2, n, &toggle)
    }
    fn arithmetic(&mut self, a: &Expr, b: &Expr, sub: &str) -> Word {
        let left = self.word(a);
        let right = self.word(b);
        if self.builder.cells.arithmetic == Arithmetic::Prefix {
            return self.prefix(&left, &right, sub);
        }
        let mut c = sub.to_owned();
        let mut out = vec![];
        for (k, (l, r)) in left.iter().zip(right).enumerate() {
            let v = self.gate(Xor2, &r, sub);
            let p = self.gate(Xor2, l, &v);
            out.push(self.gate(Xor2, &p, &c));
            if k + 1 < left.len() {
                let g = self.gate(And2, l, &v);
                let t = self.gate(And2, &p, &c);
                c = self.gate(Xor2, &g, &t);
            }
        }
        out
    }
    fn prefix(&mut self, left: &Word, right: &Word, sub: &str) -> Word {
        // G and P are mutually exclusive, so the OR in G_hi + P_hi.G_lo
        // is an XOR. No propagate cell is needed for a completed prefix.
        let mut terms = vec![];
        let mut propagate = vec![];
        for (i, (a, b)) in left.iter().zip(right).enumerate() {
            let v = self.gate(Xor2, b, sub);
            let p = self.gate(Xor2, a, &v);
            if i + 1 < left.len() {
                let g = self.gate(And2, a, &v);
                if i == 0 {
                    let cin = self.gate(And2, &p, sub);
                    terms.push((self.gate(Xor2, &g, &cin), String::from("0")));
                } else {
                    terms.push((g, p.clone()));
                }
            }
            propagate.push(p);
        }
        prefix_scan(&mut terms, |_, (lg, lp), (hg, hp)| {
            let term = self.gate(And2, hp, lg);
            (self.gate(Xor2, hg, &term), self.gate(And2, hp, lp))
        });
        propagate
            .iter()
            .zip(std::iter::once(sub).chain(terms.iter().map(|(g, _)| g.as_str())))
            .map(|(p, c)| self.gate(Xor2, p, c))
            .collect()
    }

    fn word(&mut self, e: &Expr) -> Word {
        match &e.op {
            Op::Input(i) => self.inputs[*i..*i + e.width].to_vec(),
            Op::Concat(parts) => parts.iter().rev().flat_map(|p| self.word(p)).collect(),
            Op::Signal(slot, bit) => self.signals[*slot][*bit..*bit + e.width].to_vec(),
            Op::Constant(v) => (0..e.width).map(|i| ((v >> i) & 1).to_string()).collect(),
            Op::Not(a) => self.word(a).iter().map(|x| self.gate(Inv, x, "")).collect(),
            Op::Select(s, y, n) => {
                let sel = self.word(s).remove(0);
                if let (Op::Binary('-', a, b), Op::Binary('+', c, d)) = (&y.op, &n.op)
                    && a == c
                    && b == d
                {
                    return self.arithmetic(a, b, &sel);
                }
                self.word(y)
                    .iter()
                    .zip(self.word(n))
                    .map(|(a, b)| self.select(&sel, a, &b))
                    .collect()
            }
            Op::Binary('+', a, b) => self.arithmetic(a, b, "0"),
            Op::Binary('-', a, b) => self.arithmetic(a, b, "1"),
            Op::Binary('=', a, b) => {
                if self.builder.cells.balanced_eq {
                    let mut level: Word = self
                        .word(a)
                        .iter()
                        .zip(self.word(b))
                        .map(|(l, r)| {
                            let neq = self.gate(Xor2, l, &r);
                            self.gate(Inv, &neq, "")
                        })
                        .collect();
                    while level.len() > 1 {
                        level = level
                            .chunks(2)
                            .map(|pair| match pair {
                                [x, y] => self.gate(And2, x, y),
                                [x] => x.clone(),
                                _ => unreachable!(),
                            })
                            .collect();
                    }
                    return level;
                }
                let mut same = String::from("1");
                for (l, r) in self.word(a).iter().zip(self.word(b)) {
                    let neq = self.gate(Xor2, l, &r);
                    let eq = self.gate(Inv, &neq, "");
                    same = self.gate(And2, &same, &eq);
                }
                vec![same]
            }
            Op::Binary(op, a, b) => self
                .word(a)
                .iter()
                .zip(self.word(b))
                .map(|(l, r)| match op {
                    '&' => self.gate(And2, l, &r),
                    '^' => self.gate(Xor2, l, &r),
                    '|' => {
                        let x = self.gate(Xor2, l, &r);
                        let g = self.gate(And2, l, &r);
                        self.gate(Xor2, &x, &g)
                    }
                    _ => unreachable!(),
                })
                .collect(),
        }
    }
}

pub(super) fn map(
    program: &Program,
    inputs: &[String],
    outputs: &[String],
    names: BTreeSet<String>,
    map: &Map,
) -> Result<Vec<Instance>> {
    let builder = mapping::Builder {
        cells: map,
        instances: vec![],
        names,
        bit: None,
    };
    let mut m = Mapper {
        builder,
        cache: BTreeMap::new(),
        inputs,
        signals: vec![vec![]; program.assignments.len()],
    };
    for &slot in &program.order {
        m.signals[slot] = m.word(&program.assignments[slot]);
        if m.builder.instances.len() > 65536 {
            return Err("Excessive gate expansion".into());
        }
    }
    let mut drivers: Vec<_> = program
        .outputs
        .iter()
        .flat_map(|&slot| m.signals[slot].iter().cloned())
        .collect();
    if let Some(seq) = &program.seq {
        let first = outputs.len() - seq.q.len();
        let fanout = map.reset_fanout.unwrap_or(seq.q.len());
        let mut run = String::new();
        for (i, d) in drivers[first..].iter_mut().enumerate() {
            if i.is_multiple_of(fanout) {
                run = m.builder.invert(&format!("run_{}", i / fanout), &seq.reset);
            }
            *d = m.gate(And2, d, &run);
        }
    }
    let input_names: BTreeSet<_> = inputs.iter().collect();
    let mut aliases = BTreeMap::new();
    for (i, (mut src, y)) in drivers.into_iter().zip(outputs).enumerate() {
        if matches!(src.as_str(), "0" | "1") {
            return Err("Constant output needs a tie cell".into());
        }
        if input_names.contains(&src) || aliases.contains_key(&src) {
            let temp = m.builder.invert(&format!("buf_{i}_n"), &src);
            src = m.builder.invert(&format!("buf_{i}"), &temp);
        }
        aliases.insert(src, y);
    }
    // Drop unused operations from folded constants and rename output drivers.
    let mut live: BTreeSet<String> = aliases.keys().cloned().collect();
    let mut cells = vec![];
    for mut inst in std::mem::take(&mut m.builder.instances).into_iter().rev() {
        if !live.contains(&inst.pins[&map.cells[&inst.kind].pins["Y"]]) {
            continue;
        }
        for pin in inst.pins.values_mut() {
            live.insert(pin.clone());
            if let Some(y) = aliases.get(pin) {
                *pin = (*y).clone()
            }
        }
        cells.push(inst)
    }
    cells.reverse();
    if let Some(seq) = &program.seq {
        live.insert(seq.clock.clone());
        m.builder.instances = cells;
        for (i, (d, q)) in seq.d.iter().zip(&seq.q).enumerate() {
            m.builder.emit(
                Dff,
                &format!("dff_{i}"),
                &[("CLK", &seq.clock), ("D", d), ("Q", q)],
            );
        }
        cells = m.builder.instances;
    }
    if cells.len() > 32768 || inputs.iter().any(|i| !live.contains(i)) {
        return Err("Unused input or gate limit exceeded".into());
    }
    Ok(cells)
}
