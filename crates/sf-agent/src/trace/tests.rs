use super::*;
use serde_json::json;

#[test]
#[ignore = "operator-selected local read-only timed snapshot"]
fn pinned_trace_replay() {
    let p = std::env::var_os("SF_TRACE_CATALOG").expect("SF_TRACE_CATALOG");
    let projects = sf_db::read_json(Path::new(&p)).unwrap();
    let row = &projects["projects"][0];
    let db = Path::new(row["db"].as_str().unwrap());
    let head = row["snapshot"]["head"].as_str().unwrap();
    let gds = row["snapshot"]["gds_sha256"].as_str().unwrap();
    let pre = sf_db::read_json(&db.join("r4/manifest.json")).unwrap();
    let routed = pre["data"]["layout_sha256"].as_str().unwrap();
    assert!(resolve(db, head, gds, false, true, None).is_err());
    assert!(resolve(db, head, routed, true, true, None).is_err());
    assert!(resolve(db, "stale", gds, true, true, None).is_err());
    for (fill, hold) in [(true, true), (true, false), (false, true)] {
        let bytes = if fill { gds } else { routed };
        let tr = resolve(db, head, bytes, fill, hold, None).unwrap();
        assert!(tr.missing.is_empty());
        assert!(tr.nodes.iter().all(|n| n.anchor.is_some()
            && !n.boxes.is_empty()
            && n.boxes.len() == n.shape_ids.len()));
        assert!(tr.nodes.iter().any(|n| n.id == tr.startpoint));
        assert_eq!(tr.nodes.last().unwrap().id, tr.endpoint);
        let nets: BTreeSet<_> = tr.nodes.iter().map(TraceNode::net_id).collect();
        let shapes: BTreeSet<_> = tr.nodes.iter().flat_map(|n| n.shape_ids.iter()).collect();
        println!(
            "post={fill} hold={hold} wns_ns={:.8} nodes={} nets={} shapes={} bbox={:?}",
            tr.wns_ns,
            tr.nodes.len(),
            nets.len(),
            shapes.len(),
            tr.bounds
        );
        if fill && hold {
            assert_eq!(
                resolve(db, head, gds, true, true, Some(&tr.corner)).unwrap(),
                tr
            );
        }
    }
}

fn row(name: &str, wns: f64) -> Value {
    json!({"corner":name,"hold":{"wns_ns":wns,"endpoints":1,"violations":u32::from(wns<0.),"startpoint":"port:d","endpoint":"pin:f/D","critical_path":[{"id":"port:d","net":"d"},{"id":"pin:f/D","net":"d"}]}})
}

#[test]
fn minimum_by_check_and_explicit_corner() {
    let mut t = row("all", -0.01);
    t["hold"]["corner"] = json!("fast");
    t["corners"] = json!([row("slow", 0.1), row("fast", -0.01)]);
    assert_eq!(choose(&t, "hold", None).unwrap()["corner"], "fast");
    assert_eq!(choose(&t, "hold", Some("slow")).unwrap()["corner"], "slow");
    assert!(choose(&t, "hold", Some("unknown")).is_err());
    let mut bad = t.clone();
    bad["hold"]["endpoint"] = json!("pin:other/D");
    assert!(choose(&bad, "hold", None).is_err());
    bad = t.clone();
    bad["corners"][0]["corner"] = json!("fast");
    assert!(choose(&bad, "hold", None).is_err());
    t["corners"][1]["hold"]["violations"] = json!(0);
    assert!(choose(&t, "hold", None).is_err());
}

fn fixture(root: &Path, pins: Value, rect: [i64; 4]) -> (String, String) {
    use sf_db::{Database, write, write_json};
    let gds = digest(b"demo GDS");
    let project = digest(b"demo project");
    let mapped = digest(b"demo netlist");
    let mut db = Database::create(root, |dir| {
        write(&dir.join("input"), b"demo project")?;
        Ok(json!({"project_sha256":project,"release_allowed":false,"timing_enabled":true}))
    })
    .unwrap();
    for stage in ["synth", "place", "route"] {
        db = db
            .commit(&db.current().head, stage, "test", |dir| {
                write(&dir.join("input"), stage.as_bytes())?;
                Ok(json!({"project_sha256":project,"release_allowed":false}))
            })
            .unwrap();
    }
    db=db.commit(&db.current().head,"stream","test",|dir|{
        std::fs::create_dir(dir.join("artifacts")).unwrap();
        write(&dir.join("artifacts/layout.gds"),b"demo GDS")?;
        write_json(&dir.join("state.json"), &json!({
            "schema":"siliconforge.fabric-stage.v1","phase":"stream","project_sha256":project,
            "build":{"schema":"siliconforge.fabric-result.v1","stage":"stream",
                "top":"demo","layout_sha256":gds,"mapped_sha256":mapped,"project_sha256":project,
                "die":[0,0,100,100],"dbu_per_micron":1000,"release_allowed":false,
                "pin_access":pins,"labels":[{"text":"d","at":[10,20]}],
                "wires":[{"kind":"trunk","net":"d","rect":rect,"layer":[9,0]},
                    {"kind":"via","net":"d","rect":[14,16,16,20],"layer":[7,1]},
                    {"kind":"via","net":"s","rect":[80,81,82,83],"layer":[7,1]}]
            }
        }))?;
        Ok(json!({"project_sha256":project,"release_allowed":false,"layout_sha256":gds,
            "summary":{"mapped_sha256":mapped,"top":"demo","die":[0,0,100,100],"dbu_per_micron":1000}}))
    }).unwrap();
    db=db.commit(&db.current().head,"sta","test",|dir|{
        let sdc=digest(b"demo sdc");
        let library=digest(b"demo library");
        let binding=json!({"stage":"pre_fill_routing","stream_head":db.current().head,
            "layout_sha256":gds,"mapped_sha256":mapped,"project_sha256":project,
            "sdc_sha256":sdc,"library_sha256":library});
        let mut t=row("nominal",0.075);
        let fields=json!({"schema":"siliconforge.sta.v1","top":"demo","binding":binding,
            "mapped_sha256":mapped,"sdc_sha256":sdc,"library_sha256":library,"release_allowed":false,
            "estimated":true,"parasitics":{"spef_sha256":digest(b"demo spef")}});
        t.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        write_json(&dir.join("timing.json"),&t)?;
        write(&dir.join("routing.spef"),b"demo spef")?;
        Ok(json!({"project_sha256":project,"release_allowed":false,"layout_sha256":gds,
            "timing":{"binding":binding}}))
    }).unwrap();
    (db.current().head.clone(), gds)
}

fn temp_test(f: impl FnOnce(&Path)) {
    let base = std::env::temp_dir().canonicalize().unwrap();
    let path = base.join(format!(
        "sf-trace-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    f(&path);
    assert!(path.canonicalize().unwrap().starts_with(&base));
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn matches_exact_objects_and_revalidates_assets() {
    temp_test(|db| {
        let pins = json!([{"instance":"f","pin":"D","net":"d","at":[25,18]}]);
        let (head, gds) = fixture(db, pins, [8, 15, 24, 21]);
        let trace = resolve(db, &head, &gds, false, true, None).unwrap();
        assert_eq!(trace.nodes.len(), 2);
        assert!(trace.missing.is_empty());
        assert_eq!(trace.bounds, [8, 15, 25, 21]);
        let n = &trace.nodes[1];
        assert_eq!(n.instance_id().as_deref(), Some("inst:f"));
        assert_eq!(n.net_id(), "net:d");
        assert_eq!(n.anchor, Some([25, 18]));
        assert_eq!(n.shape_ids, ["wire:9/0@8,15,24,21", "via:7/1@14,16,16,20"]);
        assert!(resolve(db, &head, "wrong-gds", false, true, None).is_err());
        assert!(resolve(db, &head, &gds, true, true, None).is_err());
        std::fs::write(db.join("r4/state.json"), b"{}").unwrap();
        assert!(resolve(db, &head, &gds, false, true, None).is_err());
    })
}

#[test]
fn unmatched_terminal_is_explicit() {
    temp_test(|db| {
        let (head, gds) = fixture(db, json!([]), [8, 15, 24, 21]);
        let t = resolve(db, &head, &gds, false, true, None).unwrap();
        assert_eq!(t.missing, ["pin:f/D"]);
        assert_eq!(t.nodes[1].anchor, None);
    })
}

#[test]
fn rejects_wrong_net_and_out_of_die_geometry() {
    for (net, rect) in [("other", [8, 15, 24, 21]), ("d", [8, 15, 101, 21])] {
        temp_test(|db| {
            let pins = json!([{"instance":"f","pin":"D","net":net,"at":[23,18]}]);
            let (head, gds) = fixture(db, pins, rect);
            assert!(resolve(db, &head, &gds, false, true, None).is_err());
        })
    }
}
