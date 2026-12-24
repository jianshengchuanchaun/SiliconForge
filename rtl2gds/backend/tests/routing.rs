use rtl2gds_backend::{place, Options, Placement};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const LEF: &str = include_str!("../examples/tiny.lef");
const V: &str = include_str!("../examples/tiny.v");
const TECH: &str = include_str!("../examples/route.json");

fn tiny(grid: Option<(usize, usize)>) -> Placement {
    place(
        LEF,
        V,
        Options {
            grid,
            ..Default::default()
        },
    )
    .unwrap()
}

fn objects<'a>(doc: &'a Value, key: &str) -> &'a [Value] {
    doc[key].as_array().unwrap()
}

fn rect(shape: &Value) -> [i64; 4] {
    serde_json::from_value(shape["rect"].clone()).unwrap()
}

// Read the stream-out contract back from disk format. Compute terminal
// coordinates independently of the library's private LEF and route structures.
fn assert_tiny_geometry(p: &Placement, stream: &Value) -> BTreeMap<String, usize> {
    assert_eq!(stream["schema"], "siliconforge.physical.v1");
    assert_eq!(stream["top"], "tiny");
    assert_eq!(stream["dbu_per_micron"], 1000);
    assert_eq!(stream["routed"], true);
    let (w, h) = p.floorplan().die;
    assert_eq!(stream["die"], json!([0, 0, w, h]));
    assert_eq!(objects(stream, "instances").len(), 10);
    assert_eq!(objects(stream, "nets").len(), 15);

    let design = p.design();
    let mut expected = BTreeMap::new();
    for (i, net) in design.nets.iter().enumerate() {
        for (cell, pin) in &net.pins {
            let loc = p.locations()[*cell];
            let inst = &design.cells[*cell];
            let (x, y) = loc.lower_left(design, p.floorplan());
            let width = if inst.master == "XOR2_X1" { 800 } else { 600 };
            let fs = loc.row % 2 == 1;
            let json_cell = &objects(stream, "instances")[*cell];
            assert_eq!(
                *json_cell,
                json!({"name":inst.name,"master":inst.master,"x":x,"y":y,
                "width":width,"height":1000,"orient":if fs {"FS"} else {"N"}})
            );
            let (px, py) = match pin.as_str() {
                "A" => (100, 300),
                "B" => (100, 700),
                "Y" => (width - 100, 500),
                _ => panic!("unknown pin"),
            };
            let (cx, cy) = (x + px, y + if fs { 1000 - py } else { py });
            expected.insert(
                (net.name.as_str(), Some(inst.name.as_str()), pin.as_str()),
                [cx - 40, cy - 40, cx + 40, cy + 40],
            );
        }
        if let Some((x, y)) = p.floorplan().ports[i] {
            expected.insert(
                (net.name.as_str(), None, net.name.as_str()),
                [x - 40, y - 40, x + 40, y + 40],
            );
        }
    }
    assert_eq!(expected.len(), 38);
    let mut counts = BTreeMap::new();
    let mut all: Vec<(&str, &str, [i64; 4])> = Vec::new();
    for net in objects(stream, "nets") {
        let name = net["name"].as_str().unwrap();
        let pins = objects(net, "terminals");
        assert!(pins.len() >= 2);
        for pin in pins {
            let key = (name, pin["instance"].as_str(), pin["pin"].as_str().unwrap());
            assert_eq!(pin["layer"], "M1");
            assert_eq!(expected.remove(&key), Some(rect(pin)));
        }
        let shapes = objects(net, "shapes");
        assert!(!shapes.is_empty());
        for shape in shapes {
            let [x, y, u, v] = rect(shape);
            let layer = shape["layer"].as_str().unwrap();
            *counts.entry(layer.to_owned()).or_insert(0) += 1;
            match layer {
                "M1" | "M2" | "M3" => assert_eq!((u - x).min(v - y), 80),
                "V1" | "V2" => assert_eq!((u - x, v - y), (40, 40)),
                _ => panic!("unexpected layer {layer}"),
            };
        }
        let mut geometry = Vec::new();
        for shape in pins.iter().chain(shapes) {
            let layer = shape["layer"].as_str().unwrap();
            let [x, y, u, v] = rect(shape);
            assert!(x >= 0 && y >= 0 && x < u && y < v && u <= w && v <= h);
            // Check square spacing by direct pairwise comparison.
            for &(owner, other, [l, b, r, t]) in &all {
                if other == layer && (name != owner || layer.starts_with('V')) {
                    assert!(x >= r + 80 || y >= t + 80 || l >= u + 80 || b >= v + 80);
                }
            }
            all.push((name, layer, [x, y, u, v]));
            let plane = ["M1", "V1", "M2", "V2", "M3"]
                .iter()
                .position(|s| *s == layer)
                .unwrap();
            geometry.push((plane, [x, y, u, v]));
        }
        // Flood-fill positive-area overlaps. Cuts connect only through metal
        // that encloses them on every side. Include any detached stubs.
        let mut seen = BTreeSet::from([0]);
        let mut queue = vec![0];
        while let Some(i) = queue.pop() {
            let (z, [x, y, u, v]) = geometry[i];
            for (j, &(plane, [l, b, r, t])) in geometry.iter().enumerate() {
                if seen.contains(&j) {
                    continue;
                }
                let connected = match z.abs_diff(plane) {
                    0 => z % 2 == 0 && x < r && l < u && y < t && b < v,
                    1 if z % 2 == 0 => x + 20 <= l && y + 20 <= b && u >= r + 20 && v >= t + 20,
                    1 => l + 20 <= x && b + 20 <= y && r >= u + 20 && t >= v + 20,
                    _ => false,
                };
                if connected {
                    seen.insert(j);
                    queue.push(j);
                }
            }
        }
        assert_eq!(seen.len(), geometry.len(), "open net {name}");
    }
    assert!(expected.is_empty());
    counts
}

#[test]
fn routed_stream_is_repeatable_and_physically_connected() {
    for (grid, length, vias) in [(None, 23580, 8), (Some((17, 2)), 24348, 19)] {
        let p = tiny(grid);
        let first = p.route(TECH).unwrap();
        let again = tiny(grid).route(TECH).unwrap();
        assert_eq!(first.physical_json, again.physical_json);
        assert_eq!(first.report_json, again.report_json);
        let stream: Value = serde_json::from_str(&first.physical_json).unwrap();
        let counts = assert_tiny_geometry(&p, &stream);
        if grid.is_some() {
            assert_eq!(counts["V2"], 2);
            assert!(counts["M3"] > 0);
        }
        let report: Value = serde_json::from_str(&first.report_json).unwrap();
        assert_eq!(report["routed_nets"], 15);
        assert_eq!(report["stage"], "routed");
        assert_eq!(report["terminal_count"], 38);
        assert_eq!(report["wire_length_dbu"], length);
        assert_eq!(report["via_count"], vias);
        assert_eq!(report["release_allowed"], false);
        assert_eq!(
            report["verification"],
            json!({"drc":"NOT_RUN","lvs":"NOT_RUN"})
        );
        assert_eq!(report["route_checks"]["open_nets"], 0);
    }
}

#[test]
fn manufacturing_grid_snaps_routes_without_editing_pin_rectangles() {
    let lef = LEF.replacen("0.06 0.26 0.14 0.34", "0.06 0.265 0.14 0.350", 1);
    let v = "module example(input a,b, output z); XOR2_X1 u (.A(a),.B(b),.Y(z)); endmodule";
    let p = place(
        &lef,
        v,
        Options {
            grid: Some((4, 1)),
            ..Default::default()
        },
    )
    .unwrap();
    let mut tech: Value = serde_json::from_str(TECH).unwrap();
    tech["manufacturing_grid"] = json!(5);
    let output = p.route(&tech.to_string()).unwrap();
    let doc: Value = serde_json::from_str(&output.physical_json).unwrap();
    for n in objects(&doc, "nets") {
        for shape in objects(n, "shapes") {
            assert!(rect(shape).into_iter().all(|v| v % 5 == 0));
        }
        if n["name"] == "a" {
            let pin = objects(n, "terminals")
                .iter()
                .find(|p| p["instance"] == "u")
                .unwrap();
            assert_eq!(rect(pin), [460, 1265, 540, 1350]);
            // The exact center y=1307.5 is equidistant from 1305 and 1310.
            assert!(objects(n, "shapes").iter().any(|s| rect(s)[1] == 1265));
        }
    }
}

#[test]
fn manufacturing_grid_is_opt_in_and_rejects_incompatible_steps_or_fixed_io() {
    let p = tiny(None);
    let mut tech: Value = serde_json::from_str(TECH).unwrap();
    tech["manufacturing_grid"] = json!(1);
    assert_eq!(
        p.route(TECH).unwrap().physical_json,
        p.route(&tech.to_string()).unwrap().physical_json
    );
    for grid in [-1, 0, 3, 41] {
        tech["manufacturing_grid"] = json!(grid);
        assert!(p.route(&tech.to_string()).is_err());
    }
    tech["manufacturing_grid"] = json!(5);
    assert!(p.route(&tech.to_string()).unwrap_err().contains("fixed IO"));
    tech["grid_step"] = json!(79);
    assert!(p
        .route(&tech.to_string())
        .unwrap_err()
        .contains("grid_step"));
}

#[test]
fn two_metals_are_sufficient_for_the_default_layout() {
    let mut tech: Value = serde_json::from_str(TECH).unwrap();
    tech["cuts"] = json!(["V1"]);
    tech["metals"] = json!(["M1", "M2"]);
    let p = tiny(None);
    let routed = p.route(&tech.to_string()).unwrap();
    let stream = serde_json::from_str(&routed.physical_json).unwrap();
    let counts = assert_tiny_geometry(&p, &stream);
    assert_eq!(counts.len(), 3);
    assert!(counts["V1"] > 0);
}

#[test]
fn reject_bad_technology_instead_of_relaxing_constraints() {
    let p = tiny(None);
    for (key, value) in [
        ("dbu_per_micron", json!(2000)),
        ("schema", json!("test")),
        ("cuts", json!(["M2", "V2"])),
        ("cuts", json!(["V1"])),
        ("metals", json!(["M9", "M2", "M3"])),
        ("metals", json!([])),
        ("spacing", json!(79)),
        ("wire_width", json!(60)),
        ("enclosure", json!(21)),
        ("cut_size", json!(39)),
        ("cut_size", json!(-2)),
        ("grid_step", json!(81)),
        ("unsupported", json!(true)),
    ] {
        let mut tech: Value = serde_json::from_str(TECH).unwrap();
        tech[key] = value;
        assert!(p.route(&tech.to_string()).is_err(), "{key}");
    }
    assert!(p
        .route(&TECH.replace('{', "{\"schema\":\"duplicate\","))
        .is_err());
}

#[test]
fn unsupported_ports_and_impossible_spacing_do_not_produce_a_route() {
    let pin = "RECT 0.06 0.26 0.14 0.34 ;";
    for replacement in [format!("{pin} {pin}"), pin.replace("0.14", "0.13")] {
        let p = place(&LEF.replacen(pin, &replacement, 1), V, Options::default()).unwrap();
        assert!(p.route(TECH).is_err());
    }
    let p = tiny(None);
    let mut tech: Value = serde_json::from_str(TECH).unwrap();
    tech["spacing"] = json!(5000);
    assert!(p
        .route(&tech.to_string())
        .unwrap_err()
        .contains("no legal path"));
    tech["spacing"] = json!(80);
    tech["grid_step"] = json!(1);
    assert!(p.route(&tech.to_string()).unwrap_err().contains("vertices"));
}
