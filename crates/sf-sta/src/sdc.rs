//! Declarative SDC subset, no Tcl evaluation. Internal units are ps and fF.
use super::{Design, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(PartialEq)]
pub(super) struct Constraints {
    pub period: f64,
    pub clock_slew: f64,
    pub input_slew: f64,
    pub input: [f64; 2],
    pub output: [f64; 2],
    pub uncertainty: [f64; 2],
    pub load: f64,
}

pub(super) fn parse(d: &Design, sdc: &str, clock: Option<&str>) -> Result<Constraints> {
    let ports: BTreeSet<_> = d
        .inputs
        .iter()
        .map(String::as_str)
        .filter(|n| Some(*n) != clock)
        .collect();
    let mut fields = BTreeMap::new();
    for (i, line) in sdc.lines().enumerate() {
        let line = line.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let (cmd, target) = line.split_once('[').unwrap_or((line, ""));
        let words: Vec<_> = cmd.split_whitespace().collect();
        let error = || format!("Unsupported or incomplete SDC at line {}", i + 1);
        let group = if let Some(list) = target
            .strip_prefix("get_ports {")
            .and_then(|t| t.strip_suffix("}]"))
        {
            let names = list.split_whitespace();
            if names.clone().count() != ports.len() || names.collect::<BTreeSet<_>>() != ports {
                return Err("SDC must constrain every data input exactly once".into());
            }
            "inputs"
        } else {
            target
        };
        let (key, v) = match (words.as_slice(), group) {
            (["set_units", "-time", "ns", "-capacitance", "pF"], "") => ("units", "1"),
            (["create_clock", "-name", "core", "-period", n], target)
                if target == clock.map_or_else(String::new, |p| format!("get_ports {p}]")) =>
            {
                ("period", *n)
            }
            (["set_clock_transition", n], "get_clocks core]") => ("clock", *n),
            (["set_clock_uncertainty", "-setup", n], "get_clocks core]") => ("setup", *n),
            (["set_clock_uncertainty", "-hold", n], "get_clocks core]") => ("hold", *n),
            (["set_input_transition", n], "inputs") if target != "inputs" => ("slew", *n),
            (["set_input_delay", "-clock", "core", "-max", n], "inputs") if target != "inputs" => {
                ("in_max", *n)
            }
            (["set_input_delay", "-clock", "core", "-min", n], "inputs") if target != "inputs" => {
                ("in_min", *n)
            }
            (["set_output_delay", "-clock", "core", "-max", n], "all_outputs]") => ("out_max", *n),
            (["set_output_delay", "-clock", "core", "-min", n], "all_outputs]") => ("out_min", *n),
            (["set_load", n], "all_outputs]") => ("cap", *n),
            _ => return Err(error()),
        };
        let n = v.parse::<f64>().map_err(|_| error())? * 1000.;
        if !n.is_finite() || n.abs() > 1e10 || fields.insert(key, n).is_some() {
            return Err(error());
        }
    }
    let get = |key| {
        fields
            .get(key)
            .copied()
            .ok_or_else(|| format!("Missing SDC field {key}"))
    };
    get("units")?;
    let c = Constraints {
        period: get("period")?,
        clock_slew: get("clock")?,
        input_slew: get("slew")?,
        input: [get("in_max")?, get("in_min")?],
        output: [get("out_max")?, get("out_min")?],
        uncertainty: [get("setup")?, get("hold")?],
        load: get("cap")?,
    };
    if c.period <= 0.
        || c.clock_slew <= 0.
        || c.input_slew <= 0.
        || c.load < 0.
        || c.uncertainty.iter().any(|x| *x < 0.)
        || c.input[0] < c.input[1]
        || c.output[0] < c.output[1]
    {
        return Err("Invalid period, uncertainty, input/output budget, transition or load".into());
    }
    Ok(c)
}
