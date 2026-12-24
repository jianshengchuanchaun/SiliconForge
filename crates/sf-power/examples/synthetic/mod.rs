//! Public, analytically solvable, one-load fixture.
use serde_json::{Value, json};
use sf_core::sha256::digest;
use sf_db::{Database, write, write_json};
use sf_gds::{Assembly, Placed, StreamBox, StreamLabel, assemble, decode};
use std::path::Path;

fn cell(name: &str, master: &str, x: i64, y: i64) -> Placed {
    Placed {
        name: name.into(),
        master: master.into(),
        x,
        y,
        width: 1200,
        height: 800,
        orient: "N".into(),
    }
}
fn shape(layer: u16, rect: [i64; 4]) -> StreamBox {
    StreamBox {
        layer,
        datatype: 0,
        rect,
    }
}
fn pad(name: &str, y: i64) -> StreamLabel {
    StreamLabel {
        layer: 1,
        texttype: 7,
        x: 60,
        y,
        text: name.into(),
    }
}
pub fn make(root: &Path) -> Result<Value, String> {
    let lib = decode(include_bytes!("../../../../examples/pair.gds")).map_err(|e| e.to_string())?;
    let master = assemble(
        lib,
        Assembly {
            top: "ROW".into(),
            dbu_per_micron: 1000,
            die: [0, -20, 1200, 820],
            instances: vec![cell("inside", "PAD", 0, 0)],
            boxes: vec![shape(1, [0, -20, 1200, 20]), shape(1, [0, 780, 1200, 820])],
            labels: vec![pad("G", 0), pad("P", 800)],
        },
    )?;
    let mut boxes = vec![];
    let mut wires = vec![];
    let mut pads = json!({});
    for (net, bottom, top, y, xs) in [
        ("G", 100, 2300, 800, [80, 1000, 2320]),
        ("P", 300, 2100, 1600, [220, 1400, 2180]),
    ] {
        let mut draw = |kind: &str, layer: u16, rect: [i64; 4]| {
            boxes.push(shape(layer, rect));
            wires.push(json!({"kind":kind,"net":net,"layer":[layer,0],"rect":rect}));
        };
        let mut at = vec![];
        for a in [bottom, top] {
            draw("ring", 4, [xs[0] - 50, a - 50, xs[2] + 50, a + 50]);
            for x in xs {
                draw("via", 7, [x - 10, a - 10, x + 10, a + 10]);
                at.push([x, a]);
            }
        }
        for x in xs {
            draw(
                if x == xs[1] { "stripe" } else { "ring" },
                3,
                [x - 50, bottom - 50, x + 50, top + 50],
            );
        }
        let x = xs[1];
        draw("rail_access", 2, [x - 60, y - 20, x + 60, y + 20]);
        for layer in [5, 6] {
            draw("via", layer, [x - 10, y - 10, x + 10, y + 10])
        }
        pads[net] = json!(at);
    }
    let gds = assemble(
        master,
        Assembly {
            top: "PDN".into(),
            dbu_per_micron: 1000,
            die: [0, 0, 2400, 2400],
            instances: vec![cell("U", "ROW", 600, 800)],
            boxes,
            labels: vec![],
        },
    )?
    .encode();
    let tech = json!({"schema":"siliconforge.fabric.v1","supply":["G","P"],"metals":[[1,0],[2,0],[3,0],[4,0]],
        "vias":[[5,0],[6,0],[7,0]],"dbu_per_micron":1000});
    let binding = digest(&gds);
    let tech_bytes = serde_json::to_vec(&tech).unwrap();
    let spec =
        serde_json::to_vec(&json!({"tech":"tech.json","sha256":{"tech.json":digest(&tech_bytes)}}))
            .unwrap();
    let sha = digest(&spec);
    let build = json!({"schema":"siliconforge.fabric-result.v1","dbu_per_micron":1000,"top":"PDN",
        "wires":wires,"project_sha256":sha,"layout_sha256":binding,"release_allowed":false,
        "instances":[{"name":"U","role":"active","master":"ROW","orient":"N","x":600,"y":800,"width":1200,"height":800}]});
    let mut db = Database::create(root, |p| {
        std::fs::create_dir(p.join("inputs")).map_err(|e| e.to_string())?;
        write(&p.join("inputs/project.json"), &spec)?;
        write(&p.join("inputs/tech.json"), &tech_bytes)?;
        Ok(json!({"project_sha256":sha,"release_allowed":false}))
    })?;
    for stage in ["synth", "place", "route"] {
        db = db.commit(&db.current().head, stage, "demo", |p| {
            write(&p.join("synthetic.txt"), b"Analytic circuit fixture")?;
            Ok(json!({"project_sha256":sha,"release_allowed":false}))
        })?;
    }
    db.commit(&db.current().head, "stream", "demo", |p| {
        std::fs::create_dir(p.join("artifacts")).map_err(|e| e.to_string())?;
        write(&p.join("artifacts/layout.gds"), &gds)?;
        write_json(&p.join("artifacts/build.json"), &build)?;
        Ok(json!({"project_sha256":sha,"layout_sha256":binding,"release_allowed":false}))
    })?;
    let metals = (1..=4)
        .map(|n| {
            json!({"layer":[n,0],"width_dbu":if n<3{40}else{100},
        "sheet_ohm":1.0,"max_dc_ma":2.0})
        })
        .collect::<Vec<_>>();
    let vias = (5..=7)
        .map(|n| json!({"layer":[n,0],"cut_dbu":20,"ohm":1.0,"max_dc_ma":2.0}))
        .collect::<Vec<_>>();
    Ok(
        json!({"schema":"siliconforge.power-profile.v1","scenario":"analytic","layout_sha256":binding,
        "positive":"P","return_net":"G","nominal_v":0.8,"max_drop_mv":40,"rail_label_datatype":7,
        "metal":metals,"via":vias,"sources_dbu":pads,"current_ua":{"U":1000},
        "resistance_source":"one ohm per square or cut, synthetic","current_source":"synthetic one mA sink",
        "limit_source":"two mA DC and five percent combined drop, synthetic","pad_source":"all ring crossings ideal"}),
    )
}

/// Independent series feeds on the two vertical stripes, directly above the
/// load's rail accesses. The only nonzero die currents flow through the two
/// vertical stacks and the short horizontal rail to each load.
pub fn contacted(mut v: Value) -> Value {
    let mut materials = vec![];
    for group in ["metal", "via"] {
        for item in v[group].as_array().unwrap() {
            materials.push(json!({"layer":item["layer"],"material":"analytic",
                "alpha_per_c":0.01,"valid_min_c":0,"valid_max_c":100}));
        }
    }
    for field in ["sources_dbu", "current_ua"] {
        v.as_object_mut().unwrap().remove(field);
    }
    v["schema"] = json!("siliconforge.power-profile.v2");
    v["scenario"] = json!("analytic with independent board feeds");
    v["current_source"] =
        json!("synthetic 100 MHz switching load plus internal and leakage current");
    v["pad_source"] =
        json!("synthetic contacts on vertical stripes with independent series resistance");
    v["operating_point"] = json!({
        "frequency_mhz":100,"operating_c":75,"reference_c":25,"dc_limits_c":75,
        "materials":materials,
        "contacts":{
            "P":[{"id":"V1","layer":[3,0],"xy_dbu":[1400,1600],
                "contact_ohm":1,"package_ohm":2,"max_dc_ma":2}],
            "G":[{"id":"G1","layer":[3,0],"xy_dbu":[1000,800],
                "contact_ohm":1,"package_ohm":3,"max_dc_ma":2}]},
        "activity":{"U":{"leakage_ua":100,"internal_ua":500,"load_ff":10000,"rises_per_cycle":0.5}}
    });
    v
}
