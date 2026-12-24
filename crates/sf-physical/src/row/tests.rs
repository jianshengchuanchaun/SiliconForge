//! Synthetic row plans only. GDS tests operate in memory.
use super::*;
use sf_core::Point;

fn baseline() -> Value {
    json!({
        "schema":"siliconforge.row.v1","top":"UNIT_ROW","dbu_per_micron":1000,
        "die":[0,0,3600,1600],"origin":[300,300],"width":3000,"height":1000,
        "site_width":100,"orient":"N",
        "masters":{"GATE":400,"CAP":100,"TIE":200,"F6":600,"F4":400,"F3":300,"F1":100},
        "cells":[{"name":"U0","master":"GATE"},{"name":"U1","master":"GATE"}]
    })
}

fn parse(plan: &Value) -> Result<Row> {
    Row::parse(&serde_json::to_vec(plan).unwrap())
}

#[test]
fn rail_membership_is_geometric_not_a_bounding_box_test() {
    let pt = |x, y| Point { x, y };
    let mut branched = [
        pt(0, 5),
        pt(0, 10),
        pt(10, 10),
        pt(10, 5),
        pt(7, 5),
        pt(7, 1),
        pt(3, 1),
        pt(3, 5),
    ];
    assert!(geometry::covers_band(&branched, 10, 5, 10));
    assert!(!geometry::covers_band(&branched, 11, 5, 10));
    assert!(!geometry::covers_band(&branched, 10, -5, -2));
    // Same extrema as the requested band, but a notch cuts into the metal.
    branched[5].y = 8;
    branched[6].y = 8;
    assert!(!geometry::covers_band(&branched, 10, 5, 10));
    assert!(geometry::covers_band(&branched, 10, 8, 10));
    branched[6].x = 4;
    assert!(!geometry::covers_band(&branched, 10, 8, 10));
}

fn powered() -> (Value, Vec<u8>) {
    let lib = sf_gds::decode(include_bytes!("../../../../examples/pair.gds")).unwrap();
    let master = sf_gds::assemble(
        lib,
        Assembly {
            top: "POWERED".into(),
            dbu_per_micron: 1000,
            die: [0, -50, 1200, 900],
            instances: vec![Placed {
                name: "leaf".into(),
                master: "PAD".into(),
                x: 0,
                y: 0,
                width: 1200,
                height: 800,
                orient: "N".into(),
            }],
            boxes: [[0, 0, 1200, 50], [0, 750, 1200, 850]]
                .into_iter()
                .map(|rect| StreamBox {
                    layer: 9,
                    datatype: 0,
                    rect,
                })
                .collect(),
            labels: [("GROUND", 10), ("POWER", 800)]
                .into_iter()
                .map(|(name, y)| StreamLabel {
                    layer: 9,
                    texttype: 7,
                    x: 0,
                    y,
                    text: name.into(),
                })
                .collect(),
        },
    )
    .unwrap()
    .encode();
    let mut p = baseline();
    p["masters"] = json!({"POWERED":1200});
    p["cells"] = json!([{"master":"POWERED","name":"U0"},{"master":"POWERED","name":"U1"}]);
    p["height"] = json!(800);
    p["width"] = json!(2400);
    p["orient"] = json!("FS");
    p["library_sha256"] = json!(digest(&master));
    p["rails"] = json!([
        {"net":"GROUND","layer":[9,0],"text_layer":[9,7],"y":[0,50],"check_masters":true},
        {"net":"POWER","layer":[9,0],"text_layer":[9,7],"y":[750,850],"check_masters":true}
    ]);
    p["ports"] = json!([{"name":"IN","layer":[4,0],"text_layer":[4,7],"rect":[0,10,100,110]}]);
    p["labels"] = json!([{"text":"OUT","layer":[4,7],"at":[200,100]}]);
    p["boxes"] = json!([{"layer":[4,0],"rect":[150,10,250,110]}]);
    p["density"] = json!([{"layer":[11,1],"window":[100,1200,300,1300],
                       "tile":[40,40],"pitch":[100,100],"grid":10}]);
    p["via_arrays"] = json!([{"layer":[12,1],"window":[100,1300,200,1400],
                       "tile":[40,40],"pitch":[100,100],"grid":10}]);
    (p, master)
}

#[test]
fn real_gds_dry_run_matches_mirrored_stream_ports_and_nonflattened_children() {
    let (p, raw) = powered();
    let preview = parse(&p).unwrap().report();
    let (bytes, result) = link(parse(&p).unwrap(), raw).unwrap();
    for key in ["instances", "boxes", "labels", "gaps", "plan_sha256"] {
        assert_eq!(result[key], preview[key]);
    }
    assert_eq!(result["layout_sha256"], digest(&bytes));
    assert_eq!(result["library_verified"], true);
    assert_eq!(result["release_allowed"], false);
    assert_eq!(
        result["verification"],
        json!({"drc":"NOT_RUN","lvs":"NOT_RUN"})
    );
    let doc = sf_gds::decode(&bytes).unwrap();
    assert_eq!(doc.layout().cells.len(), 3);
    let top = &doc.layout().cells[&CellId("UNIT_ROW".into())];
    assert_eq!(top.instances.len(), 2);
    assert_eq!(top.instances[1].origin, Point { x: 1500, y: 1100 });
    assert!(top.instances.iter().all(|i| i.transform.unwrap().reflected));
    assert_eq!(top.shapes.len(), 7);
    let rails: Vec<_> = top
        .shapes
        .iter()
        .filter(|s| s.layer == 9)
        .map(|s| [s.rect.min.x, s.rect.min.y, s.rect.max.x, s.rect.max.y])
        .collect();
    assert_eq!(rails, [[300, 1050, 2700, 1100], [300, 250, 2700, 350]]);
    for (name, x, y) in [
        ("GROUND", 1500, 1075),
        ("POWER", 1500, 300),
        ("IN", 50, 60),
        ("OUT", 200, 100),
    ] {
        let label = top.texts.iter().find(|t| t.string == name).unwrap();
        assert_eq!(label.origin, Point { x, y });
    }
}

#[test]
fn rejects_unpinned_metal_or_labels_wrong_units_and_an_altered_stream() {
    let (p, raw) = powered();
    for (key, val) in [
        ("layer", json!([8, 0])),
        ("text_layer", json!([9, 3])),
        ("y", json!([0, 51])),
        ("net", json!("OTHER")),
    ] {
        let mut q = p.clone();
        q["rails"][0][key] = val;
        assert!(link(parse(&q).unwrap(), raw.clone()).is_err());
    }
    let mut q = p.clone();
    q["dbu_per_micron"] = json!(2000);
    assert!(link(parse(&q).unwrap(), raw.clone()).is_err());
    let mut changed = raw;
    changed[11] ^= 1;
    assert!(
        link(parse(&p).unwrap(), changed)
            .unwrap_err()
            .contains("fingerprint")
    );
}

#[test]
fn active_anchors_are_absolute_grid_aligned_and_keep_order() {
    let mut p = baseline();
    p["cells"][1]["x"] = json!(1700);
    let row = parse(&p).unwrap();
    assert_eq!(row.instances[0].x, 300);
    assert_eq!(row.instances[1].x, 1700);
    assert_eq!(row.gaps, [[700, 1700], [2100, 3300]]);
    for x in [i64::MIN, 0, 301, 1400, 1700, 2200, i64::MAX] {
        p["cells"][0]["x"] = json!(x);
        assert!(parse(&p).is_err(), "illegal active x={x}");
    }
    let mut p = baseline();
    p["tap"] = json!({"master":"TIE","offset":600,"pitch":1000});
    p["cells"][0]["name"] = json!("SF_TAP_0");
    assert!(parse(&p).is_err());
}

#[test]
fn malformed_grids_derived_overflow_unknown_and_duplicate_fields_fail_closed() {
    let p = baseline();
    for (key, val) in [
        ("unknown", json!(true)),
        ("orient", json!("S")),
        ("site_width", json!(0)),
        ("width", json!(1234)),
        ("width", json!(1.25)),
        ("height", json!(i64::MAX)),
        ("origin", json!([i64::MIN, 0])),
        ("die", json!([0, 0, 4294967296_i64, 10])),
        ("tap", json!({"master":"TIE","offset":0,"pitch":100})),
        ("tap", json!({"master":"TIE","offset":i64::MAX,"pitch":400})),
        ("endcaps", json!({"left":"ABSENT","right":"CAP"})),
        ("fillers", json!(["F1", "F1"])),
        (
            "labels",
            json!([{"layer":[4,0],"at":[4000,0],"text":"outside"}]),
        ),
        ("boxes", json!([{"layer":[4,0],"rect":[0,0,0,1]}])),
    ] {
        let mut q = p.clone();
        q[key] = val;
        assert!(parse(&q).is_err(), "invalid {key} passed");
    }
    let dup = serde_json::to_string(&p)
        .unwrap()
        .replace(r#""GATE":400"#, r#""GATE":500,"GATE":400"#);
    assert!(Row::parse(dup.as_bytes()).is_err());
    let (mut q, _) = powered();
    q["rails"][1]["y"] = json!([49, 300]);
    assert!(parse(&q).is_err());
    q["rails"][1]["y"] = json!([0, i64::MIN]);
    assert!(parse(&q).is_err());
    q["rails"][1]["y"] = json!([i64::MIN, 500]);
    assert!(parse(&q).is_err());
}

#[test]
fn stages_a_baseline_before_inserting_caps_taps_and_fillers() {
    let mut p = baseline();
    let raw = parse(&p).unwrap().report();
    assert_eq!(raw["gaps"], json!([[1100, 3300]]));
    assert_eq!(raw["counts"]["filler"], 0);
    assert_eq!(raw["library_verified"], false);
    p["endcaps"] = json!({"left":"CAP","right":"CAP"});
    p["tap"] = json!({"master":"TIE","offset":800,"pitch":1200});
    p["fillers"] = json!(["F6", "F4", "F3", "F1"]);
    let row = parse(&p).unwrap();
    let report = row.report();
    assert!(row.gaps.is_empty());
    assert_eq!(report["counts"]["tap"], 2);
    assert_eq!(row.instances.first().unwrap().name, "SF_END_L");
    assert_eq!(row.instances.last().unwrap().name, "SF_END_R");
    let mut x = 300;
    let mut active = vec![];
    let mut taps = vec![];
    for i in &row.instances {
        assert_eq!(i.x, x);
        x += i.width;
        match i.role {
            "active" => active.push((i.name.as_str(), i.x)),
            "tap" => taps.push(i.x),
            _ => {}
        }
    }
    assert_eq!(x, 3300);
    assert_eq!(taps, [1100, 2300]);
    assert_eq!(active, [("U0", 400), ("U1", 1300)]);
}

#[test]
fn exact_tiling_can_skip_the_widest_filler_or_defer_a_cell_across_a_tap() {
    let mut p = baseline();
    p["width"] = json!(1600);
    p["fillers"] = json!(["F6", "F4"]);
    let row = parse(&p).unwrap();
    assert_eq!(row.instances[2].master, "F4");
    assert_eq!(row.instances[3].master, "F4");
    p["width"] = json!(1700);
    assert!(parse(&p).is_err());
    p["width"] = json!(1200);
    p["cells"] = json!([{"name":"U0","master":"GATE"}]);
    p["tap"] = json!({"master":"TIE","offset":600,"pitch":1200});
    p["fillers"] = json!(["F3"]);
    let row = parse(&p).unwrap();
    assert_eq!(row.instances.last().unwrap().x, 1100);
    assert_eq!(row.instances.last().unwrap().name, "U0");
    assert!(row.gaps.is_empty());
}
