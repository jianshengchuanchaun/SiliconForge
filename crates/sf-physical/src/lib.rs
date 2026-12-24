//! Link a routed signal design to complete standard cell streams.
//! Independent from the GUI and Calibre. This stage never grants signoff.
use serde::Deserialize;
use serde_json::{Value, json};
use sf_core::{CellId, sha256::digest};
use sf_gds::{Assembly, Placed, StreamBox, StreamLabel};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::Path,
};
mod connectivity;
mod def;
mod density;
pub mod fabric;
mod ports;
pub mod postfill;
pub mod project;
pub mod row;
pub mod synthesis;

type Bbox = [i64; 4];
type Layer = [u16; 2];
type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Design {
    schema: String,
    top: String,
    dbu_per_micron: i64,
    die: Bbox,
    routed: bool,
    instances: Vec<Instance>,
    nets: Vec<Net>,
}
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Instance {
    name: String,
    master: String,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    orient: String,
}
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Net {
    name: String,
    terminals: Vec<Pin>,
    shapes: Vec<Shape>,
}
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Pin {
    instance: Option<String>,
    pin: String,
    layer: String,
    rect: Bbox,
}
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Shape {
    layer: String,
    rect: Bbox,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    schema: String,
    dbu_per_micron: i64,
    metals: Vec<String>,
    cuts: Vec<String>,
    wire_width: i64,
    spacing: i64,
    cut_size: i64,
    enclosure: i64,
    grid_step: i64,
    #[serde(default = "unit_grid")]
    manufacturing_grid: i64,
}
fn unit_grid() -> i64 {
    1
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Map {
    schema: String,
    layers: BTreeMap<String, Layer>,
    pin_text: Layer,
    die: Option<Layer>,
    library_sha256: String,
    route_sha256: String,
    purpose: String,
    #[serde(default)]
    supply_ports: Vec<ports::Supply>,
}

fn load(path: &Path, mib: u64) -> Result<Vec<u8>> {
    let f = File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    let limit = mib * 1024 * 1024;
    let mut bytes = Vec::new();
    f.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err(format!("Expected nonempty input up to {mib} MiB."));
    }
    Ok(bytes)
}
fn json_input<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map_err(|e| e.to_string())
}
fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && name.bytes().all(|b| b.is_ascii_graphic())
}
fn validate(d: &Design, rules: &Rules, map: &Map) -> Result<()> {
    if d.schema != "siliconforge.physical.v1"
        || !d.routed
        || d.instances.is_empty()
        || d.nets.is_empty()
        || !valid_name(&d.top)
    {
        return Err("A completed physical signal route with a named top is required.".into());
    }
    if rules.schema != "siliconforge.route.v1"
        || map.schema != "siliconforge.stream.v1"
        || !matches!(map.purpose.as_str(), "demo" | "physical")
        || d.dbu_per_micron <= 0
        || rules.dbu_per_micron != d.dbu_per_micron
        || rules.metals.len() < 2
        || rules.metals.len() > 16
        || rules.cuts.len() + 1 != rules.metals.len()
        || ![
            rules.wire_width,
            rules.spacing,
            rules.cut_size,
            rules.grid_step,
            rules.manufacturing_grid,
        ]
        .iter()
        .all(|v| *v > 0 && *v <= i32::MAX as i64)
        || rules.grid_step % rules.manufacturing_grid != 0
        || rules.wire_width % (2 * rules.manufacturing_grid) != 0
        || rules.cut_size % (2 * rules.manufacturing_grid) != 0
        || !(0..=i32::MAX as i64).contains(&rules.enclosure)
    {
        return Err("Invalid routing rules, layer stack, purpose or DBU.".into());
    }
    let layers: BTreeSet<_> = rules.metals.iter().chain(&rules.cuts).collect();
    let pairs: BTreeSet<_> = map
        .layers
        .values()
        .copied()
        .chain(map.die)
        .chain([map.pin_text])
        .collect();
    if layers.len() != rules.metals.len() + rules.cuts.len()
        || !layers.iter().all(|s| valid_name(s))
        || layers != map.layers.keys().collect()
        || pairs.len() != layers.len() + 1 + usize::from(map.die.is_some())
    {
        return Err("Incomplete or ambiguous stream map.".into());
    }
    let [x, y, w, h] = d.die;
    if x != 0
        || y != 0
        || !(1..=i32::MAX as i64).contains(&w)
        || !(1..=i32::MAX as i64).contains(&h)
    {
        return Err("Expected a positive backend die at origin in GDS range.".into());
    }
    let mut names = BTreeSet::new();
    for i in &d.instances {
        if !names.insert(&i.name)
            || !valid_name(&i.name)
            || !valid_name(&i.master)
            || !matches!(i.orient.as_str(), "N" | "FS")
            || i.x < 0
            || i.y < 0
            || i.width <= 0
            || i.height <= 0
            || i.width > w
            || i.height > h
            || i.x > w - i.width
            || i.y > h - i.height
        {
            return Err("Duplicate or invalid placement, dimension or orientation.".into());
        }
    }
    Ok(())
}

// A signal access must land on the actual master geometry at the transformed
// position. Requiring a named rectangular access avoids swapping equal-size pins.
fn check_pins(d: &Design, lib: &sf_gds::Document, map: &Map) -> Result<()> {
    let index: BTreeMap<_, _> = d.instances.iter().map(|v| (v.name.as_str(), v)).collect();
    let mut used = BTreeSet::new();
    for n in &d.nets {
        for pin in &n.terminals {
            let Some(name) = pin.instance.as_deref() else {
                continue;
            };
            let i = *index
                .get(name)
                .ok_or("Unknown instance on routed terminal.")?;
            used.insert(name);
            let master = lib
                .layout()
                .cells
                .get(&CellId(i.master.clone()))
                .ok_or_else(|| format!("Missing physical master {}.", i.master))?;
            let [mut l, b, mut r, t] = pin.rect;
            l -= i.x;
            r -= i.x;
            let (b, t) = if i.orient == "FS" {
                (i.y + i.height - t, i.y + i.height - b)
            } else {
                (b - i.y, t - i.y)
            };
            let layer = map.layers[&pin.layer];
            let rect_ok = master.shapes.iter().any(|s| {
                let q = s.rect;
                [s.layer, s.datatype] == layer
                    && [q.min.x, q.min.y, q.max.x, q.max.y] == [l, b, r, t]
            });
            let label_ok = master.texts.iter().any(|s| {
                [s.layer, s.text_type] == map.pin_text
                    && s.string == pin.pin
                    && (l..=r).contains(&s.origin.x)
                    && (b..=t).contains(&s.origin.y)
            });
            if l < 0 || b < 0 || r > i.width || t > i.height || !rect_ok || !label_ok {
                return Err(format!(
                    "Physical pin mismatch: {name}/{}. Check orientation, GDS map and LEF access.",
                    pin.pin
                ));
            }
        }
    }
    if used.len() != d.instances.len() {
        return Err("Instance without connected pins.".into());
    }
    Ok(())
}

fn build(
    design: Design,
    map: &Map,
    lib: sf_gds::Document,
    labels: Vec<StreamLabel>,
) -> Result<(Vec<u8>, usize, usize)> {
    let mut spec = Assembly {
        top: design.top,
        die: design.die,
        dbu_per_micron: design.dbu_per_micron,
        instances: Vec::new(),
        boxes: Vec::new(),
        labels,
    };
    for i in design.instances {
        spec.instances.push(Placed {
            name: i.name,
            master: i.master,
            x: i.x,
            y: i.y,
            width: i.width,
            height: i.height,
            orient: i.orient,
        });
    }
    if let Some([layer, datatype]) = map.die {
        spec.boxes.push(StreamBox {
            layer,
            datatype,
            rect: design.die,
        });
    }
    for n in design.nets {
        for pin in n.terminals.into_iter().filter(|p| p.instance.is_none()) {
            let [layer, datatype] = map.layers[&pin.layer];
            spec.boxes.push(StreamBox {
                layer,
                datatype,
                rect: pin.rect,
            });
            let [x, y, r, t] = pin.rect;
            spec.labels.push(StreamLabel {
                layer: map.pin_text[0],
                texttype: map.pin_text[1],
                x: (x + r) / 2,
                y: (y + t) / 2,
                text: pin.pin,
            });
        }
        for s in n.shapes {
            let [layer, datatype] = map.layers[&s.layer];
            spec.boxes.push(StreamBox {
                layer,
                datatype,
                rect: s.rect,
            });
        }
    }
    let (boxes, ports) = (spec.boxes.len(), spec.labels.len());
    let doc = sf_gds::assemble(lib, spec)?;
    Ok((doc.encode(), boxes, ports))
}

/// The directory is a single backend invocation. No path is read from its JSON.
pub fn stream_out(
    dir: &Path,
    cells: &Path,
    route: &Path,
    stream: &Path,
    output: &Path,
) -> Result<Value> {
    let geometry = load(&dir.join("physical.json"), 128)?;
    let def = load(&dir.join("placed.def"), 64)?;
    let report = load(&dir.join("report.json"), 1)?;
    let master = load(cells, 512)?;
    let config = load(route, 1)?;
    let mapping = load(stream, 1)?;
    let d: Design = json_input(&geometry)?;
    let rules: Rules = json_input(&config)?;
    let map: Map = json_input(&mapping)?;
    validate(&d, &rules, &map)?;
    if map.library_sha256 != digest(&master) || map.route_sha256 != digest(&config) {
        return Err(
            "Physical master library or route configuration changed. Check the stream map.".into(),
        );
    }
    let meta: Value = json_input(&report)?;
    if meta["schema_version"] != 1
        || meta["stage"] != "routed"
        || meta["routed"] != true
        || meta["legal"] != true
        || meta["design"] != d.top
        || meta["dbu_per_micron"] != d.dbu_per_micron
        || meta["nets"] != d.nets.len()
        || meta["instances"] != d.instances.len()
        || meta["routed_nets"] != d.nets.len()
        || meta["die_dbu"] != json!(d.die)
    {
        return Err("Placement report and completed physical design do not agree.".into());
    }
    def::check(
        std::str::from_utf8(&def).map_err(|_| "Expected UTF-8 DEF.")?,
        &d,
    )?;
    let vias = connectivity::check(&d, &rules)?;
    let lib = sf_gds::decode(&master).map_err(|e| e.to_string())?;
    check_pins(&d, &lib, &map)?;
    let (top, instances, nets, grid) = (
        d.top.clone(),
        d.instances.len(),
        d.nets.len(),
        d.dbu_per_micron,
    );
    let pins = d.nets.iter().map(|n| n.terminals.len()).sum::<usize>();
    if meta["terminal_count"] != pins
        || meta["via_count"] != vias
        || meta["ports"]
            != d.nets
                .iter()
                .flat_map(|n| &n.terminals)
                .filter(|t| t.instance.is_none())
                .count()
        || [
            "open_nets",
            "shorts",
            "spacing_violations",
            "via_enclosure_violations",
            "out_of_die",
        ]
        .iter()
        .any(|k| meta["route_checks"][k] != 0)
    {
        return Err("Backend terminal, via counts or route checks disagree.".into());
    }
    let supplies = ports::promote(&d, &lib, &map, &rules)?;
    let supply_ports: Vec<_> = supplies
        .iter()
        .map(|s| json!({"name":s.text,"xy_dbu":[s.x,s.y]}))
        .collect();
    let (out, boxes, ports) = build(d, &map, lib, supplies)?;
    let mut file =
        File::create_new(output).map_err(|e| format!("Select a new GDS output file: {e}"))?;
    file.write_all(&out)
        .and_then(|_| file.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "schema":"siliconforge.stream-out.v1","tool_version":env!("CARGO_PKG_VERSION"),
        "top":top,"purpose":map.purpose,"dbu_per_micron":grid,"instances":instances,
        "signal_nets":nets,"terminals":pins,"ports":ports,"supply_ports":supply_ports,"top_rectangles":boxes,"cuts":vias,
        "input_sha256":{"physical":digest(&geometry),"def":digest(&def),"report":digest(&report),"library":map.library_sha256,
            "stream":digest(&mapping),"route":map.route_sha256},
        "layout_sha256":digest(&out),"bytes":out.len(),
        "checks":{"placement_netlist":"MATCH","terminal_access":"MATCH","signal_components":"CONNECTED","gds_readback":"MATCH"},
        "scope":"signal routing only, excluding standard cell internals, clocks and power integrity",
        "verification":{"drc":"NOT_RUN","lvs":"NOT_RUN"},"release_allowed":false
    }))
}
