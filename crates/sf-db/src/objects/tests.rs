use super::{index, query, summary};
use serde_json::{Value, json};
use sf_core::sha256::digest;

#[test]
fn rtl_tree_is_distinct_from_physical_instances() {
    let (mut s, _) = example();
    s["hierarchy"] = json!({"top":"sample","definitions":2,"instances":[
        {"path":"sample","module":"sample","connections":{}},
        {"path":"sample.u0","module":"child","connections":{"p":"r"}}
    ]});
    let g = index(&s, None).unwrap();
    assert_eq!(summary(&g)["hierarchy"]["depth"], 2);
    assert_eq!(
        query(&g, "rtl:sample.u0").unwrap()["links"],
        json!(["rtl:sample"])
    );
    assert_eq!(query(&g, "inst:u0").unwrap()["master"], "FF");
    for invalid in ["no_parent.u0", "sample.missing.u0", "sample."] {
        s["hierarchy"]["instances"][1]["path"] = json!(invalid);
        assert!(index(&s, None).is_err());
    }
}

// A tiny structural fixture. Functional proof is the synthesis module's job.
fn example() -> (Value, Value) {
    let text = "module sample(input wire c, r, output wire q0);\n  FF u0 (.C(c), .D(r), .Q(q0));\nendmodule\n";
    let s = json!({
        "schema":"siliconforge.synthesis.v1","stage":"mapped","top":"sample","release_allowed":false,
        "clock":"c","reset":"r","register":"q","width":1,"counts":{"DFF":1},
        "inputs":["c","r"],"outputs":["q0"],"ports":["c","r","q0"],"wires":[],
        "instances":[{"name":"u0","kind":"DFF","bit":0,"master":"FF","pins":{"C":"c","D":"r","Q":"q0"}}],
        "mapped_verilog":text,"mapped_sha256":digest(text.as_bytes()),
        "rtl_sha256":digest(b"rtl"),"map_sha256":digest(b"map"),
        "verification":{"status":"PASS"}
    });
    let mut b = json!({
        "schema":"siliconforge.fabric-result.v1","stage":"place","top":"sample","release_allowed":false,
        "ports":s["ports"],"signals":3,"layout_sha256":null,"mapped_sha256":s["mapped_sha256"],
        "functional":s["verification"],"input_sha256":{"r.v":s["rtl_sha256"],"m.json":s["map_sha256"]},
        "dbu_per_micron":1000,"die":[0,0,100,100],"origin":[20,20],"rows":2,"site":10,"row_sites":4,"height":10,
        "instances":[
            {"name":"u0","master":"FF","role":"active","x":20,"y":20,"width":40,"height":10,"row":0,"orient":"N"},
            {"name":"tap","master":"TAP","role":"tap","x":20,"y":30,"width":40,"height":10,"row":1,"orient":"FS"}
        ],
        "counts":{"active":1,"tap":1},"wires":[],"geometry":{},"labels":[],"pin_access":[]
    });
    for (pin, net, x) in [("C", "c", 25), ("D", "r", 35), ("Q", "q0", 45)] {
        b["pin_access"].as_array_mut().unwrap().push(
            json!({"instance":"u0","pin":pin,"net":net,"layer":[1,0],"at":[x,25],"column":x}),
        );
    }
    (s, b)
}

fn route(b: &mut Value) {
    b["stage"] = json!("route");
    b["geometry"] = json!({"ring":2,"trunk":3,"escape":3,"via":6});
    for (net, y, x) in [
        ("c", 50, 25),
        ("r", 60, 35),
        ("q0", 70, 45),
        ("s0", 80, 0),
        ("s1", 90, 0),
    ] {
        b["labels"]
            .as_array_mut()
            .unwrap()
            .push(json!({"text":net,"at":[10,y],"layer":[3,20]}));
        let kind = if x == 0 { "ring" } else { "trunk" };
        let wires = b["wires"].as_array_mut().unwrap();
        wires.push(json!({"kind":kind,"layer":[3,0],"net":net,"rect":[5,y-1,60,y+1]}));
        if x > 0 {
            wires.push(json!({"kind":"escape","layer":[2,0],"net":net,"rect":[x-1,20,x+1,y+1]}));
            wires.push(json!({"kind":"via","layer":[4,0],"net":net,"rect":[x-1,y-1,x+1,y+1]}));
            wires.push(json!({"kind":"via","layer":[5,0],"net":net,"rect":[x-1,24,x+1,26]}));
        }
    }
}

#[test]
fn cross_probe_retains_logical_identity() {
    let (s, mut b) = example();
    let mapped = index(&s, None).unwrap();
    let placed = index(&s, Some(&b)).unwrap();
    route(&mut b);
    let routed = index(&s, Some(&b)).unwrap();
    b["layout_sha256"] = json!(digest(b"gds"));
    b["stage"] = json!("stream");
    b["wires"].as_array_mut().unwrap().reverse();
    let streamed = index(&s, Some(&b)).unwrap();
    for snapshot in [&mapped, &placed, &routed, &streamed] {
        let pin = query(snapshot, "pin:u0/C").unwrap();
        assert_eq!(pin["net"], "c");
        assert!(pin["links"].as_array().unwrap().contains(&json!("net:c")));
        assert_eq!(query(snapshot, "net:c").unwrap()["role"], "clock");
        assert!(query(snapshot, "pin:u1/C").is_err());
        assert!(summary(snapshot).get("objects").is_none());
    }
    assert!(query(&mapped, "pin:u0/C").unwrap().get("at").is_none());
    assert_eq!(query(&placed, "pin:u0/C").unwrap()["at"], json!([25, 25]));
    assert_eq!(
        query(&streamed, "inst:u0").unwrap()["bbox"],
        json!([20, 20, 60, 30])
    );
    assert_eq!(routed["objects"], streamed["objects"]);
    assert_eq!(routed["counts"]["via"], 6);
    assert_eq!(routed["counts"]["net"], 5);
    assert!(query(&streamed, "net:s0").is_ok());
    assert!(query(&mapped, "net:s0").is_err());
}

#[test]
fn rejects_stale_or_inconsistent_module_output() {
    let (mut s, mut b) = example();
    route(&mut b);
    for (path, value) in [
        ("/mapped_sha256", json!(digest(b"stale"))),
        ("/dbu_per_micron", json!(0)),
        ("/instances/0/name", json!("tap")),
        ("/instances/0/master", json!("other")),
        ("/instances/0/width", json!(i32::MAX)),
        ("/instances/1/orient", json!("N")),
        ("/labels/0/at", json!([12, 12])),
        ("/pin_access/0/net", json!("r")),
        ("/pin_access/0/at/0", json!(200)),
        ("/wires/1/net", json!("q0")),
        ("/wires/2/net", json!("r")),
        ("/wires/3/rect", json!([25, 24, 27, 26])),
        ("/wires/0/net", json!("typo")),
        ("/wires/0/rect/0", json!(2.5)),
        ("/stage", json!("place")),
        ("/geometry/escape", json!(1)),
    ] {
        let mut bad = b.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(index(&s, Some(&bad)).is_err(), "{path}");
    }
    s["instances"][0]["pins"]["C"] = json!("q0");
    assert!(index(&s, None).is_err());
}

#[test]
fn a_large_master_has_a_bounded_link_preview() {
    let mut g = super::Graph::default();
    g.add("cell", "C", json!({})).unwrap();
    for n in 0..200 {
        let id = g.add("inst", &format!("u{n}"), json!({})).unwrap();
        g.link(&id, "cell:C").unwrap();
    }
    let snap = g.finish(json!({}));
    let preview = query(&snap, "cell:C").unwrap();
    assert_eq!(preview["link_count"], 200);
    assert_eq!(preview["truncated"], true);
    assert_eq!(preview["links"].as_array().unwrap().len(), super::MAX_LINKS);
    assert_eq!(
        query(&snap, "inst:u199").unwrap()["links"],
        json!(["cell:C"])
    );
}
