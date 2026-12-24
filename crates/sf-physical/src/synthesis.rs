//! Bounded Verilog front end and scalar technology mapping. Equivalence
//! checks evaluate physical pin connections after mapping.
use super::{Result, digest, json_input, load};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(crate) mod cts;
pub(crate) mod electrical;
pub use electrical::propose_electrical;
mod elaborate;
mod expr;
mod hierarchy;
mod mapping;
mod syntax;
pub use syntax::{RtlDiagnostic, check_rtl};
#[cfg(test)]
mod tests;
mod verify;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Debug)]
#[serde(rename_all = "UPPERCASE")]
enum Kind {
    Inv,
    And2,
    Xor2,
    Nand2,
    Dff,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cell {
    master: String,
    /// Logical pin to physical pin, e.g. CLK -> CK.
    #[serde(deserialize_with = "unique")]
    pins: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Arithmetic {
    #[default]
    Ripple,
    Prefix,
}

/// Work-efficient parallel prefix scan. The upsweep reduces adjacent blocks,
/// then the downsweep fills skipped prefixes. A combine preserves operand
/// order and can represent a single carry or a generate/propagate pair.
fn prefix_scan<T>(items: &mut [T], mut combine: impl FnMut(usize, &T, &T) -> T) {
    let mut stride = 1;
    while stride < items.len() {
        for i in (2 * stride - 1..items.len()).step_by(2 * stride) {
            items[i] = combine(i, &items[i - stride], &items[i]);
        }
        stride *= 2;
    }
    stride /= 4;
    while stride > 0 {
        for i in (3 * stride - 1..items.len()).step_by(2 * stride) {
            items[i] = combine(i, &items[i - stride], &items[i]);
        }
        stride /= 2;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Map {
    #[serde(default)]
    arithmetic: Arithmetic,
    #[serde(default)]
    balanced_eq: bool,
    #[serde(default)]
    reset_fanout: Option<usize>,
    schema: String,
    #[serde(deserialize_with = "unique")]
    cells: BTreeMap<Kind, Cell>,
    #[serde(default, deserialize_with = "unique")]
    parameters: BTreeMap<String, usize>,
}

fn unique<'de, K, V, D>(d: D) -> std::result::Result<BTreeMap<K, V>, D::Error>
where
    K: Deserialize<'de> + Ord,
    V: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    use serde::de::{Error, MapAccess, Visitor};
    struct Keys<K, V>(std::marker::PhantomData<(K, V)>);
    impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> Visitor<'de> for Keys<K, V> {
        type Value = BTreeMap<K, V>;
        fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            fmt.write_str("distinct cell, pin or parameter identifiers")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut src: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) = src.next_entry()? {
                if out.insert(k, v).is_some() {
                    return Err(A::Error::custom("Duplicate synthesis mapping key"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Keys(std::marker::PhantomData))
}

impl Map {
    fn validate(&self) -> Result<()> {
        use Kind::*;
        if self.reset_fanout.is_some_and(|n| !(1..=32).contains(&n)) {
            return Err("Expected a reset fanout from 1 through 32.".into());
        }
        if self.schema != "siliconforge.synthesis-map.v1"
            || (!self.cells.contains_key(&Nand2)
                && [Inv, And2, Xor2]
                    .iter()
                    .any(|k| !self.cells.contains_key(k)))
        {
            return Err("A synthesis map needs INV/AND2/XOR2, or NAND2 for missing gates.".into());
        }
        let mut masters = BTreeSet::new();
        for (&kind, cell) in &self.cells {
            let names: &[&str] = match kind {
                Inv => &["A", "Y"],
                And2 | Xor2 | Nand2 => &["A", "B", "Y"],
                Dff if cell.pins.contains_key("QN") => &["D", "CLK", "Q", "QN"],
                Dff => &["D", "CLK", "Q"],
            };
            let mut physical = BTreeSet::new();
            if !elaborate::identifier(&cell.master)
                || !masters.insert(&cell.master)
                || cell.pins.len() != names.len()
                || names.iter().any(|&name| !cell.pins.contains_key(name))
                || cell
                    .pins
                    .values()
                    .any(|p| !elaborate::identifier(p) || !physical.insert(p))
            {
                return Err(format!(
                    "Invalid or aliased master/pin mapping for {kind:?}."
                ));
            }
        }
        Ok(())
    }
}

struct Counter {
    top: String,
    clock: String,
    reset: String,
    register: String,
    outputs: Vec<String>,
    parameters: BTreeMap<String, usize>,
}

#[derive(Deserialize, Serialize, Clone)]
struct Instance {
    name: String,
    master: String,
    kind: Kind,
    bit: Option<usize>,
    /// Physical pin name to scalar net.
    pins: BTreeMap<String, String>,
}

/// Compile unsigned logic, explicit synchronous state or a 1–32-bit counter.
/// Vectors flatten in least-significant-bit order. Compare every data and
/// state combination through 18 bits, otherwise use deterministic vectors.
/// The dedicated counter path also proves all transitions symbolically for
/// widths above 16 bits.
pub fn synthesize(rtl: &Path, map: &Path) -> Result<Value> {
    compile(&load(rtl, 1)?, &load(map, 1)?)
}

pub(crate) fn compile(rtl: &[u8], config: &[u8]) -> Result<Value> {
    let map: Map = json_input(config)?;
    map.validate()?;
    let source = std::str::from_utf8(rtl).map_err(|_| "Expected UTF-8 Verilog.")?;
    let tokens = elaborate::Tokens::lex(source)?;
    if tokens.is_hierarchical() {
        let (flat, hierarchy) = hierarchy::flatten(tokens)?;
        let mut mapped = expr::compile(&flat, config, &map, true)?;
        mapped["rtl_sha256"] = json!(digest(rtl));
        mapped["hierarchy"] = hierarchy;
        return Ok(mapped);
    }
    if tokens.is_combinational() {
        return expr::compile(source, config, &map, false);
    }
    if !map.cells.contains_key(&Kind::Dff) {
        return Err("A counter needs DFF mapping.".into());
    }
    let counter = elaborate::parse(source, &map.parameters)?;
    if map.cells.values().any(|c| c.master == counter.top) {
        return Err("Module name conflicts with a target master.".into());
    }
    let instances = mapping::lower(&counter, &map);
    let transitions = verify::counter(&counter, &map, &instances)?;
    let mut verification = json!({"status":"PASS","method":"exhaustive_mapped_transitions",
        "states":transitions/2,"transitions":transitions,"drc":"NOT_RUN","lvs":"NOT_RUN"});
    if counter.outputs.len() > 16 {
        verification["method"] = json!("symbolic_counter_and_directed_transitions");
        verification["symbolic_transitions"] = json!(2u64 << counter.outputs.len());
    }
    let meta = json!({"clock":counter.clock,"reset":counter.reset,"register":counter.register,"parameters":counter.parameters});
    Ok(report(
        rtl,
        config,
        Module {
            top: counter.top,
            inputs: vec![counter.clock, counter.reset],
            outputs: counter.outputs,
            instances,
            verification,
            meta,
        },
    ))
}

struct Module {
    top: String,
    inputs: Vec<String>,
    outputs: Vec<String>,
    instances: Vec<Instance>,
    verification: Value,
    meta: Value,
}
fn report(rtl: &[u8], config: &[u8], module: Module) -> Value {
    let Module {
        top,
        inputs,
        outputs,
        instances,
        verification,
        meta,
    } = module;
    let mut ports = inputs.clone();
    ports.extend(outputs.iter().cloned());
    let port_names: BTreeSet<_> = ports.iter().collect();
    let wires: BTreeSet<_> = instances
        .iter()
        .flat_map(|i| i.pins.values())
        .filter(|net| !port_names.contains(*net))
        .cloned()
        .collect();
    let verilog = mapping::render(&top, &inputs, &outputs, &instances, &wires);
    let mut counts = BTreeMap::new();
    for i in &instances {
        *counts.entry(i.kind).or_insert(0usize) += 1;
    }
    let mut result = json!({
        "schema":"siliconforge.synthesis.v1","stage":"mapped","tool_version":env!("CARGO_PKG_VERSION"),
        "top":top,"width":outputs.len(),
        "inputs":inputs,"outputs":outputs,"ports":ports,
        "wires":wires,"instances":instances,"counts":counts,
        "rtl_sha256":digest(rtl),"map_sha256":digest(config),
        "mapped_sha256":digest(verilog.as_bytes()),"mapped_verilog":verilog,
        "verification":verification,
        "release_allowed":false
    });
    result
        .as_object_mut()
        .unwrap()
        .extend(meta.as_object().unwrap().clone());
    result
}
