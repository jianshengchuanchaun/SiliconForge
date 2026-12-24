//! Elaborate a bounded tree of ANSI modules with named, whole-net connections.
//! Child ports alias the parent's nets, internal signals get unique names.
//! Clocked bodies merge only when every instance has the same clock and reset.
use super::*;
use elaborate::Tokens;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq)]
enum Dir {
    Input,
    Output,
    Wire,
    State,
}
type Names = BTreeMap<String, String>;
type Statement<'a> = Vec<&'a str>;

struct Child {
    model: String,
    name: String,
    pins: Names,
}
struct Definition<'a> {
    nets: BTreeMap<String, (Dir, usize)>,
    decl: Vec<(String, Dir, usize, bool)>,
    comb: Vec<Statement<'a>>,
    regs: Vec<Statement<'a>>,
    clock: Option<(String, String)>,
    children: Vec<Child>,
}
impl<'a> Definition<'a> {
    fn parse(t: &mut Tokens<'a>) -> Result<Self> {
        use Dir::*;
        let mut module = Self {
            nets: BTreeMap::new(),
            decl: vec![],
            comb: vec![],
            regs: vec![],
            clock: None,
            children: vec![],
        };
        let mut instances = BTreeSet::new();
        t.need("(")?;
        let mut prior = None;
        let mut header = true;
        while !t.eat("endmodule") {
            let dir = if header {
                if t.eat("input") {
                    Some(Input)
                } else if t.eat("output") {
                    Some(Output)
                } else if prior.is_some() {
                    None
                } else {
                    return Err("Expected ANSI ports".into());
                }
            } else if t.eat("wire") || t.eat("logic") {
                Some(Wire)
            } else if t.eat("reg") {
                Some(State)
            } else if t.eat("assign") {
                module.comb.push(statement(t)?);
                continue;
            } else if t.eat("always") || t.eat("always_ff") {
                if module.clock.is_some() {
                    return Err("Expected one clocked block per module".into());
                }
                t.need("@")?;
                t.need("(")?;
                t.need("posedge")?;
                let clock = t.name()?;
                t.need(")")?;
                let outer = t.eat("begin");
                t.need("if")?;
                t.need("(")?;
                let reset = t.name()?;
                t.need(")")?;
                module.clock = Some((clock, reset));
                for part in 0..2 {
                    if part == 1 {
                        t.need("else")?;
                    }
                    t.need("begin")?;
                    while !t.eat("end") {
                        let mut row = statement(t)?;
                        if row.len() < 3 || row[1] != "<=" {
                            return Err("Expected nonblocking assignments".into());
                        }
                        row.push(if part == 0 { "clear" } else { "update" });
                        module.regs.push(row);
                    }
                }
                if outer {
                    t.need("end")?;
                }
                continue;
            } else {
                let model = t.name()?;
                let name = t.name()?;
                if !instances.insert(name.clone()) {
                    return Err("Duplicate instance".into());
                }
                t.need("(")?;
                let mut pins = Names::new();
                loop {
                    t.need(".")?;
                    let pin = t.name()?;
                    t.need("(")?;
                    let net = t.name()?;
                    t.need(")")?;
                    if pins.insert(pin, net).is_some() {
                        return Err("Duplicate named connection".into());
                    }
                    if !t.eat(",") {
                        break;
                    }
                }
                t.need(")")?;
                t.need(";")?;
                module.children.push(Child { model, name, pins });
                continue;
            };
            let (dir, width, vector) = if let Some(dir) = dir {
                if header && !t.eat("wire") {
                    t.eat("logic");
                }
                let vector = t.peek() == Some("[");
                let width = if vector {
                    t.width(&BTreeMap::new())?
                } else {
                    1
                };
                (dir, width, vector)
            } else {
                prior.ok_or("Missing direction")?
            };
            loop {
                let name = t.name()?;
                if module.nets.insert(name.clone(), (dir, width)).is_some() {
                    return Err("Duplicate hierarchical signal".into());
                }
                module.decl.push((name, dir, width, vector));
                if header || !t.eat(",") {
                    break;
                }
            }
            if header {
                if t.eat(",") {
                    prior = Some((dir, width, vector));
                    continue;
                }
                t.need(")")?;
                header = false;
            }
            t.need(";")?;
        }
        if header
            || instances.iter().any(|n| module.nets.contains_key(n))
            || module.clock.is_some() != module.nets.values().any(|&(d, _)| d == State)
        {
            return Err("Invalid module structure".into());
        }
        Ok(module)
    }
}
fn statement<'a>(t: &mut Tokens<'a>) -> Result<Statement<'a>> {
    let mut v = vec![];
    while !t.eat(";") {
        v.push(t.take()?);
    }
    if v.is_empty() {
        return Err("Empty statement".into());
    }
    Ok(v)
}

#[derive(Default)]
struct Flat {
    decl: String,
    comb: String,
    clear: String,
    update: String,
    clock: Option<(String, String)>,
    tree: Vec<Value>,
    used: BTreeSet<String>,
    count: usize,
}
impl Flat {
    fn expand(
        &mut self,
        defs: &BTreeMap<String, Definition>,
        name: &str,
        path: &str,
        mut env: Names,
        stack: &mut Vec<String>,
    ) -> Result<()> {
        use Dir::*;
        let def = defs
            .get(name)
            .ok_or_else(|| format!("Unknown module {name}"))?;
        if stack.len() >= 32 || self.tree.len() >= 2048 || stack.iter().any(|n| n == name) {
            return Err("Recursive or oversized hierarchy".into());
        }
        // Charge declarations before cloning connection maps. Repeating a
        // child with thousands of ports must not defeat the expression limit.
        self.count += def.decl.len();
        if self.count > 131072 {
            return Err("Excessive elaboration".into());
        }
        let root = stack.is_empty();
        stack.push(name.to_owned());
        self.used.insert(name.to_owned());
        let id = self.tree.len();
        self.tree
            .push(json!({"path":path,"module":name,"connections":env}));
        if root {
            write!(self.decl, "module {name} (").unwrap();
        }
        let mut first = true;
        for (n, dir, w, vector) in &def.decl {
            let range = if *vector {
                format!("[{}:0]", w - 1)
            } else {
                String::new()
            };
            if matches!(dir, Input | Output) {
                if root {
                    let mode = if *dir == Input { "input" } else { "output" };
                    if !first {
                        self.decl.push(',');
                    }
                    write!(self.decl, "{mode} {range} {n}").unwrap();
                    env.insert(n.clone(), n.clone());
                    first = false;
                }
            } else {
                let flat = if root {
                    n.clone()
                } else {
                    format!("sfh{id}_{n}")
                };
                env.insert(n.clone(), flat);
            }
        }
        if root {
            self.decl.push_str(");\n");
        }
        for (n, dir, w, vector) in &def.decl {
            if matches!(dir, Wire | State) {
                let range = if *vector {
                    format!("[{}:0]", w - 1)
                } else {
                    String::new()
                };
                let mode = if *dir == State { "reg" } else { "wire" };
                writeln!(self.decl, "{mode} {range} {};", env[n]).unwrap();
            }
        }
        let mut driven = BTreeSet::new();
        let mut clear = BTreeSet::new();
        if let Some((c, r)) = &def.clock {
            if def.nets.get(c) != Some(&(Input, 1)) || def.nets.get(r) != Some(&(Input, 1)) {
                return Err("Expected scalar clock and reset ports".into());
            }
            let binding = (env[c].clone(), env[r].clone());
            if self.clock.as_ref().is_some_and(|x| *x != binding) {
                return Err("Multiple clock or reset domains".into());
            }
            self.clock = Some(binding);
        }
        for (reg, rows) in [(false, &def.comb), (true, &def.regs)] {
            for row in rows {
                self.count += row.len();
                if self.count > 131072 {
                    return Err("Excessive elaboration".into());
                }
                let lhs = row[0];
                let dir = def.nets.get(lhs).ok_or("Unknown driver")?.0;
                let valid = if reg {
                    dir == State
                } else {
                    matches!(dir, Output | Wire) && row.get(1) == Some(&"=")
                };
                if !valid || row.iter().skip(2).any(|s| matches!(*s, "=" | "<=")) {
                    return Err("Expected one compatible whole-net assignment".into());
                }
                let target = if reg && row.last() == Some(&"clear") {
                    if !clear.insert(lhs) {
                        return Err("Duplicate state reset".into());
                    }
                    &mut self.clear
                } else {
                    if !driven.insert(lhs) {
                        return Err("Duplicate connection driver".into());
                    }
                    if reg {
                        &mut self.update
                    } else {
                        self.comb.push_str("assign ");
                        &mut self.comb
                    }
                };
                for &s in &row[..row.len() - usize::from(reg)] {
                    if elaborate::identifier(s) {
                        target.push_str(
                            env.get(s)
                                .ok_or_else(|| format!("Unknown signal {s} in {path}"))?,
                        );
                    } else {
                        target.push_str(s);
                    }
                    target.push(' ');
                }
                target.push_str(";\n");
            }
        }
        for child in &def.children {
            let model = defs.get(&child.model).ok_or("Unknown instance model")?;
            let mut mapping = Names::new();
            for (pin, &(dir, width)) in &model.nets {
                if !matches!(dir, Input | Output) {
                    continue;
                }
                let parent = child
                    .pins
                    .get(pin)
                    .ok_or_else(|| format!("Missing pin {pin} on {}", child.name))?;
                let (pd, pw) = def.nets.get(parent).ok_or("Undeclared connection")?;
                if *pw != width
                    || dir == Output && (!matches!(pd, Wire | Output) || !driven.insert(parent))
                {
                    return Err("Port width, direction or driver mismatch".into());
                }
                mapping.insert(pin.clone(), env[parent].clone());
            }
            if mapping.len() != child.pins.len() {
                return Err("Unknown child port".into());
            }
            self.expand(
                defs,
                &child.model,
                &format!("{path}.{}", child.name),
                mapping,
                stack,
            )?;
        }
        if def.nets.iter().any(|(n, &(d, _))| {
            d != Input && !driven.contains(n.as_str()) || d == State && !clear.contains(n.as_str())
        }) {
            return Err(format!("Undriven signal in {path}"));
        }
        stack.pop();
        Ok(())
    }
}
pub(super) fn flatten(mut t: Tokens<'_>) -> Result<(String, Value)> {
    let mut defs = BTreeMap::new();
    let mut children = BTreeSet::new();
    while t.peek().is_some() {
        t.need("module")?;
        let name = t.name()?;
        let def = Definition::parse(&mut t)?;
        children.extend(def.children.iter().map(|c| c.model.clone()));
        if defs.insert(name, def).is_some() || defs.len() > 128 {
            return Err("Duplicate module or excessive definitions".into());
        }
    }
    let roots: Vec<_> = defs.keys().filter(|n| !children.contains(*n)).collect();
    let [top] = roots.as_slice() else {
        return Err("Expected a unique acyclic top module".into());
    };
    let mut flat = Flat::default();
    flat.expand(&defs, top, top, Names::new(), &mut vec![])?;
    if flat.used.len() != defs.len() {
        return Err("Unreachable hierarchy or cycle".into());
    }
    let mut source = flat.decl + &flat.comb;
    if let Some((clk, rst)) = flat.clock {
        writeln!(
            source,
            "always @(posedge {clk}) begin if ({rst}) begin {} end else begin {} end end",
            flat.clear, flat.update
        )
        .unwrap();
    }
    source.push_str("endmodule");
    Ok((
        source,
        json!({"top":top,"definitions":defs.len(),"instances":flat.tree}),
    ))
}
