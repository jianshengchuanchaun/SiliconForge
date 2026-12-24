//! Link one flat module with named scalar pin connections against the LEF library.
use crate::{db::*, lexer::Tokens, Result};
use std::collections::{BTreeMap, BTreeSet};

fn direction(t: &mut Tokens<'_>) -> Option<Direction> {
    if t.eat("input") {
        Some(Direction::Input)
    } else if t.eat("output") {
        Some(Direction::Output)
    } else {
        None
    }
}

fn identifier(t: &mut Tokens<'_>) -> Result<String> {
    let s = t.name()?;
    if matches!(
        s.as_str(),
        "module"
            | "endmodule"
            | "input"
            | "output"
            | "wire"
            | "inout"
            | "reg"
            | "logic"
            | "assign"
            | "always"
            | "generate"
            | "parameter"
            | "signed"
            | "unsigned"
    ) {
        return Err(format!("unexpected keyword {s} in identifier"));
    }
    Ok(s)
}

pub fn read(input: &str, lib: Library) -> Result<Design> {
    let mut t = Tokens::new(input, false)?;
    t.expect("module")?;
    let name = identifier(&mut t)?;
    t.expect("(")?;
    let ansi = matches!(t.peek(), Some("input" | "output"));
    let mut dir = None;
    let mut nets = Vec::new();
    let mut ids = BTreeMap::new();
    if !t.eat(")") {
        loop {
            if let Some(d) = direction(&mut t) {
                if !ansi {
                    return Err(t.err("mixed ANSI and non-ANSI ports"));
                }
                dir = Some(d);
                t.eat("wire");
            }
            let key = identifier(&mut t)?;
            if ids.insert(key.clone(), nets.len()).is_some() {
                return Err(format!("duplicate port {key}"));
            }
            nets.push(Net {
                name: key,
                port: dir,
                pins: vec![],
            });
            if t.eat(")") {
                break;
            }
            t.expect(",")?;
        }
    }
    t.expect(";")?;
    let port_count = nets.len();
    while matches!(t.peek(), Some("input" | "output" | "wire")) {
        let d = direction(&mut t);
        if d.is_some() {
            if ansi {
                return Err(t.err("port already declared in ANSI header"));
            }
            t.eat("wire");
        } else {
            t.expect("wire")?;
        }
        loop {
            let key = identifier(&mut t)?;
            if d.is_some() {
                let &id = ids
                    .get(&key)
                    .filter(|&&id| id < port_count)
                    .ok_or_else(|| format!("{key} is absent from the port list"))?;
                if nets[id].port.is_some() {
                    return Err(format!("duplicate direction for {key}"));
                }
                nets[id].port = d;
            } else {
                if ids.insert(key.clone(), nets.len()).is_some() {
                    return Err(format!("duplicate wire {key}"));
                }
                nets.push(Net {
                    name: key,
                    port: None,
                    pins: vec![],
                });
            }
            if t.eat(";") {
                break;
            }
            t.expect(",")?;
        }
    }
    for n in &nets[..port_count] {
        if n.port.is_none() {
            return Err(format!("missing direction for {}", n.name));
        }
    }
    let mut cells = Vec::new();
    let mut used = BTreeSet::new();
    let mut drivers: Vec<usize> = nets
        .iter()
        .map(|n| usize::from(n.port == Some(Direction::Input)))
        .collect();
    while !t.eat("endmodule") {
        let master = identifier(&mut t)?;
        let m = lib
            .masters
            .get(&master)
            .ok_or_else(|| format!("unknown cell master {master}"))?;
        let inst = identifier(&mut t)?;
        if !used.insert(inst.clone()) || ids.contains_key(&inst) {
            return Err(format!("duplicate instance or name collision {inst}"));
        }
        t.expect("(")?;
        let mut seen = BTreeSet::new();
        loop {
            t.expect(".")?;
            let pin = identifier(&mut t)?;
            let pd = m
                .pins
                .get(&pin)
                .ok_or_else(|| format!("unknown pin {inst}.{pin} on {master}"))?;
            if !seen.insert(pin.clone()) {
                return Err(format!("duplicate connection {inst}.{pin}"));
            }
            t.expect("(")?;
            let sig = identifier(&mut t)?;
            let &id = ids
                .get(&sig)
                .ok_or_else(|| format!("undeclared net {sig} on {inst}.{pin}"))?;
            nets[id].pins.push((cells.len(), pin));
            if *pd == Direction::Output {
                drivers[id] += 1;
            }
            t.expect(")")?;
            if t.eat(")") {
                break;
            }
            t.expect(",")?;
        }
        t.expect(";")?;
        if let Some(p) = m.pins.keys().find(|p| !seen.contains(*p)) {
            return Err(format!("missing pin {inst}.{p}"));
        }
        cells.push(Instance {
            name: inst,
            master,
            width_sites: m.width_sites,
        });
    }
    if t.peek().is_some() {
        return Err(t.err("only one module supported"));
    }
    if cells.is_empty() {
        return Err("no cell instances".into());
    }
    for (net, n) in nets.iter().zip(drivers) {
        if n != 1 {
            return Err(format!("net {} has {n} drivers, expected one", net.name));
        }
        if net.pins.len() + usize::from(net.port.is_some()) < 2 {
            return Err(format!("net {} has no load", net.name));
        }
    }
    Ok(Design {
        name,
        lib,
        cells,
        nets,
    })
}
