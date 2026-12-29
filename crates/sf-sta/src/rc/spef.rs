//! Fail-closed reader for single-valued distributed ASCII SPEF.
//! Resolve by mapped net AND endpoint, never by record order or nearest shape.
use super::*;
use std::collections::btree_map::Entry;

const MAX_BYTES: usize = 128 << 20;
const MAX_NAMES: usize = 500_000;
const MAX_NODES_PER_NET: usize = 250_000;
const MAX_PAIRS: usize = 1_000_000;

fn number(s: &str) -> Result<f64> {
    s.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && n.abs() <= 1e12)
        .filter(|n| {
            *n != 0.
                || !s
                    .split(['e', 'E'])
                    .next()
                    .unwrap_or("")
                    .bytes()
                    .any(|b| matches!(b, b'1'..=b'9'))
        })
        .ok_or_else(|| format!("Invalid scalar value {s}"))
}

fn value(s: &str, scale: f64) -> Result<f64> {
    let x = number(s)? * scale;
    if !x.is_finite() || x.is_sign_negative() || x > 1e12 {
        return Err("Out-of-range SPEF R or C".into());
    }
    Ok(x)
}

fn index(s: &str) -> Result<u32> {
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Expected a positive index".into());
    }
    s.parse().map_err(|_| "Invalid index".into())
}

fn name(s: &str) -> Result<&str> {
    if !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_$[]./".contains(&b))
    {
        Ok(s)
    } else {
        Err(format!("Unsupported SPEF identifier {s}"))
    }
}

struct Input<'a> {
    lines: std::str::Lines<'a>,
    aliases: BTreeMap<u32, &'a str>,
    ff: f64,
    ohm: f64,
    internal: bool,
    unverified_producer: bool,
}

impl<'a> Input<'a> {
    fn line(&mut self) -> Result<&'a str> {
        self.lines
            .by_ref()
            .map(str::trim)
            .find(|s| !s.is_empty() && !s.starts_with("//"))
            .ok_or_else(|| "Truncated SPEF".into())
    }

    fn field(&mut self, key: &str) -> Result<&'a str> {
        self.line()?
            .split_once(char::is_whitespace)
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v.trim())
            .ok_or_else(|| format!("Expected {key}"))
    }

    fn quoted(&mut self, key: &str) -> Result<&'a str> {
        self.field(key)?
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .filter(|v| !v.contains('"'))
            .ok_or_else(|| format!("Invalid {key}"))
    }

    fn scale(&mut self, key: &str, units: &[(&str, f64)]) -> Result<f64> {
        let words = self
            .field(key)?
            .split_ascii_whitespace()
            .collect::<Vec<_>>();
        let [n, u] = words.as_slice() else {
            return Err(format!("Bad {key} declaration"));
        };
        let factor = units
            .iter()
            .find(|(s, _)| s == u)
            .ok_or_else(|| format!("Unsupported {key} {u}"))?
            .1;
        let scale = number(n)? * factor;
        if !(1e-12..=1e12).contains(&scale) {
            return Err(format!("Invalid {key} scale"));
        }
        Ok(scale)
    }

    fn resolve(&self, raw: &str) -> Result<String> {
        let (base, suffix) = raw
            .split_once(':')
            .map_or((raw, None), |(b, p)| (b, Some(p)));
        let base = if let Some(key) = base.strip_prefix('*') {
            *self
                .aliases
                .get(&index(key)?)
                .ok_or_else(|| format!("Unmapped name {base}"))?
        } else {
            name(base)?
        };
        match suffix {
            Some(s) => Ok(format!("{base}:{}", name(s)?)),
            None => Ok(base.to_owned()),
        }
    }

    fn header(&mut self, d: &Design) -> Result<()> {
        if !matches!(
            self.quoted("*SPEF")?,
            "IEEE 1481-1998" | "IEEE 1481-2009" | "IEEE 1481-2019"
        ) || self.quoted("*DESIGN")? != name(&d.top)?
        {
            return Err("Expected IEEE SPEF for the selected top".into());
        }
        self.quoted("*DATE")?;
        let vendor = self.quoted("*VENDOR")?.trim();
        let program = self.quoted("*PROGRAM")?.trim();
        if vendor.is_empty() || program.is_empty() || self.quoted("*VERSION")?.trim().is_empty() {
            return Err("Missing SPEF producer metadata".into());
        }
        self.internal =
            vendor.eq_ignore_ascii_case("SiliconForge") || program.eq_ignore_ascii_case("sf-sta");
        self.unverified_producer = [vendor, program].iter().any(|v| {
            matches!(
                v.to_ascii_lowercase().as_str(),
                "unknown" | "none" | "n/a" | "synthetic" | "example" | "test" | "fixture"
            )
        });
        let flow = self.field("*DESIGN_FLOW")?;
        if !matches!(
            flow,
            "\"PIN_CAP NONE\""
                | "\"PIN_CAP NONE NAME_SCOPE LOCAL\""
                | "\"PIN_CAP NONE\" \"NAME_SCOPE LOCAL\""
                | "\"NAME_SCOPE LOCAL\" \"PIN_CAP NONE\""
        ) {
            return Err("Require PIN_CAP NONE and local names".into());
        }
        if self.field("*DIVIDER")? != "/"
            || self.field("*DELIMITER")? != ":"
            || !matches!(self.field("*BUS_DELIMITER")?, "[ ]" | "[]")
        {
            return Err("Unsupported SPEF name delimiters".into());
        }
        self.scale("*T_UNIT", &[("PS", 1.), ("NS", 1000.)])?;
        self.ff = self.scale("*C_UNIT", &[("FF", 1.), ("PF", 1000.)])?;
        self.ohm = self.scale("*R_UNIT", &[("OHM", 1.), ("KOHM", 1000.)])?;
        self.scale(
            "*L_UNIT",
            &[
                ("HENRY", 1.),
                ("MH", 1e-3),
                ("UH", 1e-6),
                ("NH", 1e-9),
                ("PH", 1e-12),
            ],
        )?;
        let mut section = self.line()?;
        if section == "*NAME_MAP" {
            let mut names = BTreeSet::new();
            loop {
                section = self.line()?;
                if section == "*PORTS" {
                    break;
                }
                let (id, v) = section.split_once(char::is_whitespace).ok_or("Bad alias")?;
                let i = index(id.strip_prefix('*').ok_or("Bad alias key")?)?;
                let v = name(v.trim())?;
                if self.aliases.len() >= MAX_NAMES
                    || self.aliases.insert(i, v).is_some()
                    || !names.insert(v)
                {
                    return Err("Repeated or excessive name map".into());
                }
            }
        }
        if section != "*PORTS" {
            return Err("Missing *PORTS".into());
        }
        let mut ports: BTreeMap<_, _> = d
            .inputs
            .iter()
            .map(|s| (s.as_str(), "I"))
            .chain(d.outputs.iter().map(|s| (s.as_str(), "O")))
            .collect();
        while !ports.is_empty() {
            let row = self.line()?.split_ascii_whitespace().collect::<Vec<_>>();
            let [raw, dir, extra @ ..] = row.as_slice() else {
                return Err("Invalid port".into());
            };
            let key = self.resolve(raw)?;
            if ports.remove(key.as_str()) != Some(*dir) {
                return Err(format!("Port mismatch on {key}"));
            }
            self.attributes(extra, None)?;
        }
        Ok(())
    }

    fn attributes(&self, mut attrs: &[&str], master: Option<&str>) -> Result<()> {
        let (mut coords, mut driver) = (false, false);
        while !attrs.is_empty() {
            match attrs {
                ["*C", x, y, rest @ ..] if !coords => {
                    number(x)?;
                    number(y)?;
                    coords = true;
                    attrs = rest;
                }
                ["*D", cell, rest @ ..]
                    if !driver && master == Some(self.resolve(cell)?.as_str()) =>
                {
                    driver = true;
                    attrs = rest;
                }
                _ => return Err("Unrecognized or inconsistent pin attributes".into()),
            }
        }
        Ok(())
    }
}

struct Terminal<'a> {
    id: String,
    dir: &'static str,
    master: Option<&'a str>,
    load: f64,
}

fn expected<'a>(d: &'a Design, lib: &Library, load: f64) -> Result<Map<Map<Terminal<'a>>>> {
    let mut signals = Map::<Map<Terminal>>::new();
    for (port, dir, cap) in d
        .inputs
        .iter()
        .map(|s| (s, "I", 0.))
        .chain(d.outputs.iter().map(|s| (s, "O", load)))
    {
        signals.entry(name(port)?.to_owned()).or_default().insert(
            port.clone(),
            Terminal {
                id: format!("port:{port}"),
                dir,
                master: None,
                load: cap,
            },
        );
    }
    for g in &d.instances {
        let cell = &lib.cells[&g.master];
        for (pin, net) in &g.pins {
            let key = format!("{}:{}", name(&g.name)?, name(pin)?);
            if pin.contains('/')
                || (!pin.as_bytes()[0].is_ascii_alphabetic() && !pin.starts_with('_'))
            {
                return Err(
                    "Expected a local pin name starting with a letter or underscore".into(),
                );
            }
            let term = Terminal {
                id: Point::pin(g, pin),
                dir: if pin == &cell.output { "O" } else { "I" },
                master: Some(&g.master),
                load: cell.inputs.get(pin).copied().unwrap_or(0.),
            };
            if signals
                .entry(name(net)?.to_owned())
                .or_default()
                .insert(key, term)
                .is_some()
            {
                return Err("Duplicate logical terminal".into());
            }
        }
    }
    Ok(signals)
}

#[derive(Default)]
struct Network {
    nodes: Map<usize>,
    tree: Tree,
    driver: Option<usize>,
    caps: BTreeSet<usize>,
    edges: BTreeSet<(usize, usize)>,
}
impl Network {
    fn connects(&mut self, src: &mut Input<'_>, mut pins: Map<Terminal<'_>>) -> Result<()> {
        if src.line()? != "*CONN" || pins.len() < 2 {
            return Err("Expected connected terminals".into());
        }
        while !pins.is_empty() {
            let fields = src.line()?.split_ascii_whitespace().collect::<Vec<_>>();
            let [kind, raw, dir, attrs @ ..] = fields.as_slice() else {
                return Err("Incomplete terminal".into());
            };
            let key = src.resolve(raw)?;
            let t = pins
                .remove(&key)
                .ok_or_else(|| format!("Unexpected terminal {key}"))?;
            let port = t.master.is_none();
            if *kind != if port { "*P" } else { "*I" } || *dir != t.dir {
                return Err(format!("Terminal type or direction mismatch on {key}"));
            }
            src.attributes(attrs, t.master)?;
            let i = self.tree.add(Node {
                name: key.clone(),
                id: t.id,
                load: t.load,
                ..Default::default()
            });
            self.nodes.insert(key, i);
            if port == (*dir == "I") && self.driver.replace(i).is_some() {
                return Err("Multiple SPEF drivers".into());
            }
        }
        Ok(())
    }
    fn owns(&self, net: &str, key: &str) -> bool {
        self.nodes.contains_key(key)
            || key
                .split_once(':')
                .is_some_and(|(n, i)| n == net && index(i).is_ok())
    }
    fn node(&mut self, net: &str, key: &str) -> Result<usize> {
        if let Some(i) = self.nodes.get(key) {
            return Ok(*i);
        }
        if !self.owns(net, key) || self.nodes.len() >= MAX_NODES_PER_NET {
            return Err(format!("Foreign or excessive node {key}"));
        }
        let i = self.tree.add(Node {
            name: key.to_owned(),
            ..Default::default()
        });
        self.nodes.insert(key.to_owned(), i);
        Ok(i)
    }

    // Include only normalized interconnect values, not Liberty loads or headers.
    fn fingerprint(&self) -> String {
        let mut s = String::new();
        for (key, &i) in &self.nodes {
            let n = &self.tree.nodes[i];
            writeln!(s, "{key} {:.11e}", n.cap).unwrap();
            let mut edges = n
                .near
                .iter()
                .filter_map(|&(j, r)| {
                    let k = &self.tree.nodes[j].name;
                    (k > key).then_some((k, r))
                })
                .collect::<Vec<_>>();
            edges.sort_unstable_by_key(|&(k, _)| k);
            for (k, r) in edges {
                writeln!(s, " {k} {r:.11e}").unwrap();
            }
        }
        digest(s.as_bytes())
    }
}

#[derive(Default)]
struct Totals {
    // key sorted by endpoint, plus which endpoint contributed the first row.
    pairs: BTreeMap<(String, String), (f64, bool, bool)>,
    ground: f64,
    coupling: f64,
    resistance: f64,
    sections: usize,
    nodes: usize,
    terminals: usize,
    keys: Map<String>,
}
impl Totals {
    fn mirror(&mut self, a: String, b: String, c: f64) -> Result<()> {
        let forward = a < b;
        let key = if forward { (a, b) } else { (b, a) };
        if c == 0. {
            return Err("Invalid or excessive coupling".into());
        }
        let at_limit = self.pairs.len() >= MAX_PAIRS;
        match self.pairs.entry(key) {
            Entry::Vacant(e) => {
                if at_limit {
                    return Err("Too many coupling pairs".into());
                }
                e.insert((c, forward, false));
                self.coupling += c;
            }
            Entry::Occupied(mut e) => {
                let (old, first, done) = e.get_mut();
                if *done || *first == forward || *old != c {
                    return Err("Duplicate or inconsistent coupling".into());
                }
                *done = true;
            }
        }
        Ok(())
    }
    fn distributed(
        &mut self,
        src: &mut Input<'_>,
        net: &str,
        pins: Map<Terminal<'_>>,
        declared: f64,
        delays: &mut Map<f64>,
    ) -> Result<f64> {
        self.terminals += pins.len();
        let mut tree = Network::default();
        tree.connects(src, pins)?;
        if src.line()? != "*CAP" {
            return Err("Missing *CAP".into());
        }
        let mut sum = 0.;
        let mut ids = BTreeSet::new();
        loop {
            let row = src.line()?;
            if row == "*RES" {
                break;
            }
            let fields = row.split_ascii_whitespace().collect::<Vec<_>>();
            let (id, c) = match fields.as_slice() {
                [id, node, v] => {
                    let c = value(v, src.ff)?;
                    let i = tree.node(net, &src.resolve(node)?)?;
                    if !tree.caps.insert(i) {
                        return Err("Duplicate grounded capacitance".into());
                    }
                    tree.tree.nodes[i].cap += c;
                    self.ground += c;
                    (id, c)
                }
                [id, a, b, v] => {
                    let (a, b) = (src.resolve(a)?, src.resolve(b)?);
                    let (local, peer) = match (tree.owns(net, &a), tree.owns(net, &b)) {
                        (true, false) => (a, b),
                        (false, true) => (b, a),
                        _ => {
                            return Err(
                                "Coupling must have exactly one endpoint on the current net".into(),
                            );
                        }
                    };
                    let i = tree.node(net, &local)?;
                    let c = value(v, src.ff)?;
                    self.mirror(local, peer, c)?;
                    tree.tree.nodes[i].cap += c;
                    (id, c)
                }
                _ => return Err("Invalid *CAP record".into()),
            };
            if !ids.insert(index(id)?) {
                return Err("Duplicate capacitor ID".into());
            }
            sum += c;
        }
        if sum <= 0.
            || declared <= 0.
            || (declared - sum).abs() > 1e-5 * sum + 1e-10 * (ids.len() + 1) as f64
        {
            return Err(format!(
                "*D_NET capacitance mismatch, declared {declared} fF, accounted {sum} fF"
            ));
        }
        ids.clear();
        loop {
            let row = src.line()?;
            if row == "*END" {
                break;
            }
            let fields = row.split_ascii_whitespace().collect::<Vec<_>>();
            let [id, a, b, v] = fields.as_slice() else {
                return Err("Invalid *RES record".into());
            };
            let i = tree.node(net, &src.resolve(a)?)?;
            let j = tree.node(net, &src.resolve(b)?)?;
            let r = value(v, src.ohm)?;
            if r == 0.
                || i == j
                || !ids.insert(index(id)?)
                || !tree.edges.insert((i.min(j), i.max(j)))
            {
                return Err("Zero, self-connected or repeated resistor".into());
            }
            tree.tree.join(i, j, r, 0.);
            self.resistance += r;
        }
        self.sections += ids.len();
        self.nodes += tree.nodes.len();
        tree.tree
            .elmore(tree.driver.ok_or("Missing driver")?, delays)?;
        self.keys.insert(net.to_owned(), tree.fingerprint());
        Ok(sum)
    }
}

pub(crate) fn annotate(
    bytes: &[u8],
    d: &Design,
    lib: &Library,
    graph: &mut Graph,
    load: f64,
    delays: &mut Map<f64>,
) -> Result<Value> {
    if bytes.len() > MAX_BYTES
        || !bytes.is_ascii()
        || bytes
            .iter()
            .any(|&c| c.is_ascii_control() && !c.is_ascii_whitespace())
    {
        return Err("Expected ASCII SPEF of at most 128 MiB".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Invalid text")?;
    if text.lines().any(|l| l.len() > 8192) {
        return Err("Oversized SPEF record".into());
    }
    let mut src = Input {
        lines: text.lines(),
        aliases: BTreeMap::new(),
        ff: 0.,
        ohm: 0.,
        internal: false,
        unverified_producer: false,
    };
    src.header(d)?;
    let mut wanted = expected(d, lib, load)?;
    let nets = graph.loads.len();
    if nets != wanted.len() {
        return Err("Netlist mismatch".into());
    }
    let mut total = Totals::default();
    let mut effective = 0.;
    while !wanted.is_empty() {
        let fields = src
            .field("*D_NET")?
            .split_ascii_whitespace()
            .collect::<Vec<_>>();
        let [key, v] = fields.as_slice() else {
            return Err("Invalid *D_NET".into());
        };
        let net = src.resolve(key)?;
        let pins = wanted
            .remove(&net)
            .ok_or_else(|| format!("Unknown or repeated *D_NET {net}"))?;
        let declared = value(v, src.ff)?;
        let cap = total
            .distributed(&mut src, &net, pins, declared, delays)
            .map_err(|e| format!("{net}: {e}"))?;
        let l = graph.loads.get_mut(&net).ok_or("Missing timed net")?;
        l.total_ff = l.pins_ff + cap + if d.outputs.contains(&net) { load } else { 0. };
        effective += cap;
    }
    if src.line().is_ok() {
        return Err("Unsupported records after final *END".into());
    }
    if total.pairs.values().any(|p| !p.2) {
        return Err("Missing mirrored coupling capacitor".into());
    }
    let unique = total.ground + total.coupling;
    if total.terminals != delays.len() + nets
        || delays.values().any(|v| !v.is_finite())
        || (effective - unique - total.coupling).abs() > effective * 1e-8
    {
        return Err("SPEF sink coverage or capacitance accounting error".into());
    }
    let key = digest(&serde_json::to_vec(&total.keys).map_err(|e| e.to_string())?);
    Ok(
        json!({"model":"spef-tree-elmore","nets":nets,"terminals":total.terminals,
        "timed_sinks":delays.len(),"nodes":total.nodes,"sections":total.sections,"coverage_pct":100,
        "total_cap_ff":effective,"unique_cap_ff":unique,"ground_cap_ff":total.ground,
        "coupling_pairs":total.pairs.len(),"coupling_cap_ff":total.coupling,
        "total_res_ohm":total.resistance,"spef_sha256":digest(bytes),"network_sha256":key,
        "cap_unit_ff":src.ff,"res_unit_ohm":src.ohm,"internal_export":src.internal,"unverified_producer":src.unverified_producer}),
    )
}
