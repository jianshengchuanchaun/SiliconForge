//! Bounded unsigned combinational and synchronous Verilog. All operations use equal widths,
//! bit selects and equality return a scalar and every input must be used.
use super::*;
use elaborate::Tokens;
mod lower;
mod simulate;
mod state;

#[derive(PartialEq)]
struct Expr {
    width: usize,
    op: Op,
}
#[derive(PartialEq)]
enum Op {
    Input(usize),
    Signal(usize, usize),
    Constant(u32),
    Concat(Vec<Expr>),
    Not(Box<Expr>),
    Binary(char, Box<Expr>, Box<Expr>),
    Select(Box<Expr>, Box<Expr>, Box<Expr>),
}

/// Every assignment occupies one slot. Operands reference slots, so fan-out
/// does not duplicate a predecessor's syntax tree or its computations.
struct Program {
    assignments: Vec<Expr>,
    order: Vec<usize>,
    outputs: Vec<usize>,
    seq: Option<state::Clocked>,
}
type Symbols = BTreeMap<String, (usize, usize)>;
struct Parser<'a, 'b> {
    t: Tokens<'a>,
    inputs: &'b Symbols,
    signals: &'b Symbols,
    refs: BTreeSet<usize>,
    params: &'b BTreeMap<String, usize>,
    budget: usize,
}

impl Parser<'_, '_> {
    fn expr(&mut self, min: u8) -> Result<Expr> {
        self.budget = self.budget.checked_sub(1).ok_or("Expression too large")?;
        let mut lhs = if self.t.eat("(") {
            let e = self.expr(0)?;
            self.t.need(")")?;
            e
        } else if self.t.eat("{") {
            let mut items = vec![];
            let mut width = 0;
            loop {
                let part = self.expr(0)?;
                width += part.width;
                if width > 32 {
                    return Err("Concatenation exceeds 32 bits".into());
                }
                items.push(part);
                if !self.t.eat(",") {
                    break;
                }
            }
            self.t.need("}")?;
            Expr {
                width,
                op: Op::Concat(items),
            }
        } else if self.t.eat("~") {
            let e = self.expr(8)?;
            Expr {
                width: e.width,
                op: Op::Not(Box::new(e)),
            }
        } else {
            let s = self.t.take()?;
            if let Some(&(slot, mut width)) = self.inputs.get(s).or_else(|| self.signals.get(s)) {
                let mut offset = 0;
                if self.t.eat("[") {
                    let high = self.t.value(self.params)?;
                    let low = if self.t.eat(":") {
                        self.t.value(self.params)?
                    } else {
                        high
                    };
                    self.t.need("]")?;
                    if high >= width || low > high {
                        return Err("Invalid descending bit range".into());
                    }
                    offset = low;
                    width = high - low + 1;
                }
                Expr {
                    width,
                    op: if self.inputs.contains_key(s) {
                        Op::Input(slot + offset)
                    } else {
                        self.refs.insert(slot);
                        Op::Signal(slot, offset)
                    },
                }
            } else {
                let (size, _) = s
                    .split_once('\'')
                    .ok_or("Expected an input or sized constant")?;
                let width = size
                    .parse::<usize>()
                    .map_err(|_| "Invalid constant width")?;
                if !(1..=32).contains(&width) {
                    return Err("Unsupported constant width".into());
                }
                Expr {
                    width,
                    op: Op::Constant(elaborate::literal(s)? as u32),
                }
            }
        };
        loop {
            let (p, symbol) = match self.t.peek() {
                Some("?") => (1, '?'),
                Some("|") => (2, '|'),
                Some("^") => (3, '^'),
                Some("&") => (4, '&'),
                Some("==") => (5, '='),
                Some("+") => (6, '+'),
                Some("-") => (6, '-'),
                _ => break,
            };
            if p < min {
                break;
            }
            self.t.take()?;
            if symbol == '?' {
                let yes = self.expr(0)?;
                self.t.need(":")?;
                let no = self.expr(0)?;
                if lhs.width != 1 || yes.width != no.width {
                    return Err("Expected scalar select and equal branches".into());
                }
                lhs = Expr {
                    width: yes.width,
                    op: Op::Select(Box::new(lhs), Box::new(yes), Box::new(no)),
                };
            } else {
                let rhs = self.expr(p + 1)?;
                if lhs.width != rhs.width {
                    return Err("Operand widths must agree".into());
                }
                lhs = Expr {
                    width: if symbol == '=' { 1 } else { lhs.width },
                    op: Op::Binary(symbol, Box::new(lhs), Box::new(rhs)),
                };
            }
        }
        Ok(lhs)
    }
}

/// Collect all declarations before parsing right-hand sides so a driver
/// may reference a later declaration. Every signal needs exactly one driver.
fn program(
    t: &mut Tokens<'_>,
    params: &BTreeMap<String, usize>,
    mut ports: Symbols,
    mut signals: Symbols,
    mut outputs: Vec<usize>,
    expanded: bool,
) -> Result<Program> {
    let limit = if expanded { 4096 } else { 64 };
    let mut drivers = BTreeMap::new();
    let mut regs = vec![];
    while !matches!(t.peek(), Some("endmodule" | "always" | "always_ff")) {
        let reg = t.eat("reg");
        let wire = !reg && t.eat("wire");
        let declaration = reg || wire || t.eat("logic");
        let width = if declaration && t.peek() == Some("[") {
            t.width(params)?
        } else {
            1
        };
        if !declaration {
            t.need("assign")?;
        }
        loop {
            let name = t.name()?;
            if declaration {
                let slot = signals.len();
                if slot >= limit
                    || ports.contains_key(&name)
                    || params.contains_key(&name)
                    || signals.insert(name.clone(), (slot, width)).is_some()
                {
                    return Err("Duplicate signal or assignment budget exceeded".into());
                }
            }
            if reg {
                regs.push((name.clone(), width));
            }
            if !declaration || (wire && t.peek() == Some("=")) {
                t.need("=")?;
                if drivers.len() >= limit || drivers.insert(name, t.rhs()?).is_some() {
                    return Err("Multiple drivers or assignment budget exceeded".into());
                }
            }
            if !t.eat(",") {
                break;
            }
        }
        t.need(";")?;
    }
    let seq = state::parse(t, &mut ports, &signals, &mut outputs, &mut drivers, regs)?;
    t.need("endmodule")?;
    if t.peek().is_some() || drivers.keys().ne(signals.keys()) {
        return Err("Undriven signal, unknown driver or trailing tokens".into());
    }
    let mut by_slot: Vec<_> = signals.iter().collect();
    by_slot.sort_by_key(|(_, (slot, _))| *slot);
    let mut assignments = Vec::new();
    let mut deps = Vec::new();
    let mut total = 0;
    for (name, &(_, width)) in by_slot {
        let mut parser = Parser {
            t: drivers.remove(name).ok_or("Undriven signal")?,
            params,
            inputs: &ports,
            signals: &signals,
            refs: BTreeSet::new(),
            budget: 96,
        };
        let expr = parser.expr(0)?;
        total += 96 - parser.budget;
        if total > (if expanded { 32768 } else { 256 })
            || expr.width != width
            || parser.t.peek().is_some()
        {
            return Err(format!(
                "Invalid, oversized or mismatched assignment to {name}"
            ));
        }
        assignments.push(expr);
        deps.push(parser.refs);
    }
    // Preserve declaration order as a deterministic tie-break without
    // re-scanning every signal for each node in a large hierarchy.
    let mut users = vec![Vec::new(); signals.len()];
    let mut ready = BTreeSet::new();
    for (dst, refs) in deps.iter().enumerate() {
        if refs.is_empty() {
            ready.insert(dst);
        }
        for &src in refs {
            users[src].push(dst);
        }
    }
    let mut order = Vec::with_capacity(signals.len());
    while let Some(n) = ready.pop_first() {
        order.push(n);
        for &dst in &users[n] {
            deps[dst].remove(&n);
            if deps[dst].is_empty() {
                ready.insert(dst);
            }
        }
    }
    if order.len() != signals.len() {
        return Err("Combinational loop".into());
    }
    Ok(Program {
        assignments,
        order,
        outputs,
        seq,
    })
}

pub(super) fn compile(source: &str, config: &[u8], map: &Map, expanded: bool) -> Result<Value> {
    let mut t = Tokens::lex(source)?;
    t.need("module")?;
    let top = t.name()?;
    if map.cells.values().any(|c| c.master == top) {
        return Err("Top and target master conflict".into());
    }
    let mut params = BTreeMap::new();
    if t.eat("#") {
        t.need("(")?;
        loop {
            t.parameter(&map.parameters, &mut params)?;
            if !t.eat(",") {
                break;
            }
        }
        t.need(")")?;
    }
    if map.parameters.keys().any(|k| !params.contains_key(k)) {
        return Err("Unknown parameter override".into());
    }
    t.need("(")?;
    let (mut inputs, mut outputs, mut output_slots) = (vec![], vec![], vec![]);
    let mut ports = Symbols::new();
    let mut signals = Symbols::new();
    let mut prior = None;
    loop {
        let output = t.eat("output");
        let (output, width, vector) = if output || t.eat("input") {
            if !t.eat("wire") {
                t.eat("logic");
            }
            if t.peek() == Some("[") {
                (output, t.width(&params)?, true)
            } else {
                (output, 1, false)
            }
        } else {
            prior.ok_or("Expected input or output declaration")?
        };
        let name = t.name()?;
        if params.contains_key(&name) || ports.contains_key(&name) || signals.contains_key(&name) {
            return Err("Duplicate port or parameter".into());
        }
        let flat: Vec<_> = (0..width)
            .map(|k| {
                if vector {
                    format!("{name}{k}")
                } else {
                    name.clone()
                }
            })
            .collect();
        if output {
            let slot = signals.len();
            output_slots.push(slot);
            signals.insert(name, (slot, width));
            outputs.extend(flat);
        } else {
            ports.insert(name, (inputs.len(), width));
            inputs.extend(flat);
        }
        if inputs.len() > 1024 || outputs.len() > 1024 {
            return Err("At most 1024 scalar inputs and 1024 scalar outputs".into());
        }
        prior = Some((output, width, vector));
        if !t.eat(",") {
            break;
        }
    }
    t.need(")")?;
    t.need(";")?;
    let mut names: BTreeSet<_> = inputs.iter().chain(&outputs).cloned().collect();
    if inputs.is_empty() || outputs.is_empty() || names.len() != inputs.len() + outputs.len() {
        return Err("Missing or colliding ports".into());
    }
    let program = program(&mut t, &params, ports, signals, output_slots, expanded)?;
    let (in_count, out_count) = (inputs.len(), outputs.len());
    if let Some(seq) = &program.seq {
        seq.append(&mut inputs, &mut outputs, &mut names, map)?;
    } else if map.reset_fanout.is_some() {
        return Err("Reset fanout applies only to registers".into());
    }
    let instances = lower::map(&program, &inputs, &outputs, names, map)?;
    let transitions = simulate::compare(&program, &inputs, &outputs, &instances, map)?;
    let exhaustive = inputs.len() - usize::from(program.seq.is_some()) <= 18;
    let method = match (program.seq.is_some(), exhaustive) {
        (false, true) => "exhaustive_mapped_combinational",
        (false, false) => "directed_and_deterministic_mapped_combinational",
        (true, true) => "exhaustive_mapped_state_transitions",
        (true, false) => "directed_and_deterministic_mapped_state_transitions",
    };
    let mut verification = json!({"status":"PASS","method":method,
        "transitions":transitions,"drc":"NOT_RUN","lvs":"NOT_RUN"});
    if !exhaustive {
        verification["seed"] = json!(simulate::SEED);
        verification["exhaustive"] = json!(false);
    }
    let meta = if let Some(seq) = program.seq {
        inputs.truncate(in_count);
        outputs.truncate(out_count);
        verification["state_bits"] = json!(seq.q.len());
        let mut registers = Vec::new();
        let mut offset = 0;
        for (reg, width) in &seq.state {
            registers.push(json!({"name":reg,"width":width,"q":seq.q[offset..offset+width],"d":seq.d[offset..offset+width]}));
            offset += width;
        }
        json!({"clock":seq.clock,"reset":seq.reset,"register":seq.state[0].0,"registers":registers,"parameters":params,"design_kind":"sequential"})
    } else {
        verification["states"] = json!(transitions);
        json!({"clock":null,"reset":null,"register":null,"parameters":params,"design_kind":"combinational"})
    };
    Ok(report(
        source.as_bytes(),
        config,
        Module {
            top,
            inputs,
            outputs,
            instances,
            verification,
            meta,
        },
    ))
}
