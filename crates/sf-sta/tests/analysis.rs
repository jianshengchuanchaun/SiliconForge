use serde_json::{Value, json};
use sf_sta::analyze;
use std::collections::BTreeMap;

// Hand-built RC trees. The clock has two series segments, not a lumped load.
const SPEF: &str = r#"*SPEF "IEEE 1481-1998"
*DESIGN "example"
*DATE ""
*VENDOR "Synthetic"
*PROGRAM "Fixture"
*VERSION "1"
*DESIGN_FLOW "NAME_SCOPE LOCAL" "PIN_CAP NONE"
*DIVIDER /
*DELIMITER :
*BUS_DELIMITER [ ]
*T_UNIT 1 NS
*C_UNIT 1 PF
*R_UNIT 1 KOHM
*L_UNIT 1 HENRY
*NAME_MAP
*1 ff
*2 clk
*3 inv
*4 DFF_X1
*PORTS
q O
*2 I *C 0 10
rst I
*D_NET *2 3e-3
*CONN
*I *1:CK I *C 0 5 *D *4
*P *2 I
*CAP
1 *2:1 0.001
2 *1:CK 0.002
*RES
1 *2 *2:1 0.01
2 *2:1 *1:CK 0.02
*END
*D_NET d 0.001
*CONN
*I *1:D I
*I *3:Y O
*CAP
1 *1:D 0.001
*RES
1 *3:Y *1:D 0.01
*END
*D_NET rst 0.002
*CONN
*P rst I
*I *3:A I
*CAP
1 *3:A 0.002
*RES
1 rst *3:A 0.015
*END
*D_NET q 0.0005
*CONN
*P q O
*I *1:Q O
*CAP
1 q 0.0005
*RES
1 q *1:Q 0.03
*END
"#;

fn annotated(inputs: &[&str]) -> Result<Value, String> {
    let (d, b) = example();
    let mut files = BTreeMap::new();
    let mut corners = Vec::new();
    for (i, s) in inputs.iter().enumerate() {
        let key = format!("test{i}");
        let mut lib: Value = serde_json::from_slice(MODEL).unwrap();
        lib["corner"] = json!(key);
        corners.push(lib);
        files.insert(key, s.as_bytes().to_vec());
    }
    let lib =
        serde_json::to_vec(&json!({"schema":"siliconforge.sta-corners.v1","corners":corners}))
            .unwrap();
    sf_sta::analyze_spef(&d, &b, &lib, SDC, &files)
}

#[test]
fn spef_units_elmore_coverage_and_corner_specific_propagation() {
    let slower = SPEF.replace("*1:CK 0.02", "*1:CK 0.22");
    let r = annotated(&[SPEF, &slower]).unwrap();
    assert_eq!(r["sta_backannotated"], true);
    assert_eq!(r["release_allowed"], false);
    assert_eq!(r["status"], "INCONCLUSIVE");
    assert_eq!(
        r["review_reasons"],
        json!(["SYNTHETIC_LIBRARY", "UNVERIFIED_PRODUCER"])
    );
    assert_eq!(r["parasitics"]["distinct_networks"], 2);
    assert_eq!(r["parasitics"]["terminals"], 8);
    assert_eq!(r["parasitics"]["nets"], 4);
    assert_eq!(r["parasitics"]["coverage_pct"], 100);
    assert!(r.get("spef").is_none());
    let c = &r["corners"][0];
    let rc = &c["parasitics"];
    assert_eq!(rc["sections"], 5);
    assert_eq!(rc["total_res_ohm"], 85.);
    assert_eq!(rc["total_cap_ff"], 6.5);
    assert_eq!(rc["spef_sha256"], sf_core::sha256::digest(SPEF.as_bytes()));
    assert_eq!(r["corners"][1]["parasitics"]["total_res_ohm"], 285.);
    // 10*(3+.5) + 20*(2+.5) ohm fF. Liberty CK cap counted once.
    assert_eq!(c["input_loads"]["clk"]["load_ff"], 3.5);
    let latency = |i: usize| {
        r["corners"][i]["clock_tree"]["latency_max_ns"]
            .as_f64()
            .unwrap()
    };
    assert!((latency(0) - 85e-6).abs() < 1e-12);
    assert!((latency(1) - 585e-6).abs() < 1e-12);
    // The SDC output load contributes 2 fF to q. The resistor sees the
    // full 2.5 fF downstream, independent of the routed rectangle's length.
    let path = c["hold"]["critical_path"].as_array().unwrap();
    let endpoint = path.last().unwrap();
    assert_eq!(endpoint["id"], "port:q");
    assert_eq!(endpoint["load_ff"], 2.5);
    assert!((endpoint["wire_delay_ns"].as_f64().unwrap() - 75e-6).abs() < 1e-12);
}

#[test]
fn spef_exact_hierarchy_and_no_wire_length_fallback() {
    let (mut d, mut b) = example();
    d["instances"][0]["name"] = json!("bank/ff");
    b["instances"][1]["name"] = json!("bank/ff");
    let lib: Value = serde_json::from_slice(MODEL).unwrap();
    let bytes =
        serde_json::to_vec(&json!({"schema":"siliconforge.sta-corners.v1","corners":[lib]}))
            .unwrap();
    let run = |build: &Value, text: &str| {
        sf_sta::analyze_spef(
            &d,
            build,
            &bytes,
            SDC,
            &BTreeMap::from([("DEMO_SYNTHETIC".to_owned(), text.as_bytes().to_vec())]),
        )
    };
    assert!(run(&b, SPEF).is_err());
    let named = SPEF.replace("*1 ff", "*1 bank/ff");
    let reference = run(&b, &named).unwrap();
    for wire in b["wires"].as_array_mut().unwrap() {
        wire["rect"][2] = json!(100_000);
    }
    let changed = run(&b, &named).unwrap();
    assert_ne!(changed["total_wire_um"], reference["total_wire_um"]);
    for mode in ["setup", "hold"] {
        assert_eq!(changed[mode]["wns_ns"], reference[mode]["wns_ns"]);
    }
}

#[test]
fn spef_single_quoted_flow_still_requires_local_names_and_no_pin_cap() {
    let text = SPEF.replace(
        "\"NAME_SCOPE LOCAL\" \"PIN_CAP NONE\"",
        "\"PIN_CAP NONE NAME_SCOPE LOCAL\"",
    );
    let base = annotated(&[SPEF]).unwrap();
    let parsed = annotated(&[&text]).unwrap();
    for metric in ["setup", "hold"] {
        assert_eq!(parsed[metric]["wns_ns"], base[metric]["wns_ns"]);
    }
    assert!(annotated(&[&text.replace("LOCAL", "GLOBAL")]).is_err());
    assert!(annotated(&[&text.replace("NONE", "INPUT")]).is_err());
}

#[test]
fn spef_coupling_requires_two_consistent_views() {
    let half = SPEF
        .replace("d 0.001\n*CONN", "d 0.00125\n*CONN")
        .replace("1 *1:D 0.001", "1 *1:D 0.001\n2 *1:D *3:A 0.00025");
    assert!(annotated(&[&half]).unwrap_err().contains("mirrored"));
    let full = half
        .replace("rst 0.002\n*CONN", "rst 0.00225\n*CONN")
        .replace("1 *3:A 0.002", "1 *3:A 0.002\n2 *3:A *1:D 0.00025");
    let r = annotated(&[&full]).unwrap();
    assert!(
        r["review_reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("GROUNDED_COUPLING_APPROXIMATION"))
    );
    let rc = &r["corners"][0]["parasitics"];
    assert_eq!(rc["coupling_pairs"], 1);
    assert_eq!(rc["coupling_cap_ff"], 0.25);
    assert_eq!(rc["total_cap_ff"], 7.);
    assert_eq!(rc["unique_cap_ff"], 6.75);
    assert_eq!(rc["ground_cap_ff"], 6.5);
    let bad = full.replace("2 *3:A *1:D 0.00025", "2 *3:A *1:D 0.00026");
    assert!(
        annotated(&[&bad])
            .unwrap_err()
            .contains("inconsistent coupling")
    );
}

#[test]
fn spef_malformed_omitted_or_mismatched_records_never_fall_back() {
    for (before, after) in [
        ("example", "other"),
        ("PIN_CAP NONE", "PIN_CAP INPUT_OUTPUT"),
        ("*T_UNIT 1", "*T_UNIT 0"),
        ("1 PF", "1 NF"),
        ("1 KOHM", "NaN OHM"),
        ("1 PF", "1:1:1 PF"),
        ("*4 DFF_X1", "*4 other"),
        ("*4 DFF_X1", "*2 DFF_X1"),
        ("*1:D I", "*1:D O"),
        ("*1:D I", "*1:CK I"),
        ("*3:A I", "*9:A I"),
        ("*P rst I", "*I rst I"),
        ("q O", "q I"),
        ("*D_NET q", "*D_NET rst"),
        ("*2:1 0.001", "d:1 0.001"),
        ("1 q 0.0005", "1 q 0.0004"),
        ("1 q 0.0005", "1 q 0.0005\n2 *1:Q 1e-400"),
        ("1 q 0.0005", "1 q 0.0005\n2 q 0.0"),
        ("1 *2:1 0.001", "2 *2:1 0.001"),
        ("*1:CK 0.02", "*1:CK -0.02"),
        ("*1:CK 0.02", "*1:CK inf"),
        ("*1:CK 0.02", "*1:CK 0.02:0.02:0.03"),
        ("*1:CK 0.02", "*1:CK 0.02\n3 *1:CK *2 0.01"),
        ("*1:CK 0.02", "*1:CK 0.02\n3 *1:CK *2:1 0.01"),
        ("1 q *1:Q 0.03", "1 q q 0.03"),
        ("1 q *1:Q 0.03", "1 q q:1 0.03"),
        ("1 q *1:Q 0.03", "1 q *1:Q 0.0"),
        ("1 q *1:Q 0.03", "1 q *1:Q 0.03\n*IND"),
    ] {
        assert!(SPEF.contains(before));
        let bad = SPEF.replacen(before, after, 1);
        assert!(
            annotated(&[SPEF, &bad]).is_err(),
            "unexpected acceptance of {before} -> {after}"
        );
    }
    assert!(annotated(&[SPEF.split("*D_NET q").next().unwrap()]).is_err());
    assert!(annotated(&[&format!("{SPEF}*D_NET extra")]).is_err());
}

#[test]
fn spef_reuse_detected_even_with_changed_metadata() {
    let r = annotated(&[SPEF, &SPEF.replace("Fixture", "Fixture2")]).unwrap();
    assert_eq!(r["parasitics"]["distinct_spef"], 2);
    assert_eq!(r["parasitics"]["distinct_networks"], 1);
    assert!(
        r["review_reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("REUSED_RC_NETWORK"))
    );
    let (d, b) = example();
    let c: Value = serde_json::from_slice(MODEL).unwrap();
    let lib =
        serde_json::to_vec(&json!({"schema":"siliconforge.sta-corners.v1","corners":[c]})).unwrap();
    let mut wrong = BTreeMap::from([("wrong".to_owned(), SPEF.as_bytes().to_vec())]);
    assert!(sf_sta::analyze_spef(&d, &b, &lib, SDC, &wrong).is_err());
    wrong.insert("DEMO_SYNTHETIC".into(), SPEF.as_bytes().to_vec());
    assert!(sf_sta::analyze_spef(&d, &b, &lib, SDC, &wrong).is_err());
}

const MODEL: &[u8] = include_bytes!("../../../examples/sta/demo.json");
const SDC: &str = include_str!("../../../examples/sta/counter8.sdc");
fn example() -> (Value, Value) {
    let hash = "1".repeat(64);
    let instances = json!([
        {"name":"ff","kind":"DFF","master":"DFF_X1","pins":{"D":"d","Q":"q","CK":"clk"}},
        {"name":"inv","kind":"INV","master":"INV_X1","pins":{"A":"rst","Y":"d"}}
    ]);
    let logic = json!({"top":"example","clock":"clk","mapped_sha256":hash,"inputs":["rst","clk"],"outputs":["q"],"instances":instances});
    let wires: Vec<_> = ["clk", "rst", "d", "q"]
        .into_iter()
        .map(|net| json!({"net":net,"kind":"trunk","rect":[0,0,1000,50]}))
        .collect();
    let build = json!({"top":"example","dbu_per_micron":1000,"mapped_sha256":hash,"wires":wires,
        "instances":[{"name":"inv","master":"INV_X1","role":"active"},{"name":"ff","master":"DFF_X1","role":"active"}]});
    (logic, build)
}

#[test]
fn bilinear_dff_setup_and_output_hold() {
    let (l, b) = example();
    // A smaller external setup budget isolates the D constraint in this synthetic test.
    let sdc = SDC.replace("0.200 [all_outputs]", "0.100 [all_outputs]");
    let r = analyze(&l, &b, MODEL, &sdc).unwrap();
    assert_eq!(r["status"], "PASS");
    assert_eq!(r["release_allowed"], false);
    assert_eq!(r["setup"]["endpoints"], 2);
    assert_eq!(r["setup"]["endpoint"], "pin:ff/D");
    // INV falling after rising input. Load includes 0.5 fF input + 0.12 fF wire.
    let late = 200. + 13. + 2.5 + 0.62 * 2.;
    let slew = 13. * 0.7 + 2.5 + 0.62;
    let setup = 15. + slew * 0.1 + 25. * 0.1;
    let expected = (2000. - 50. - setup - late) * 0.001;
    assert!((r["setup"]["wns_ns"].as_f64().unwrap() - expected).abs() < 1e-10);
    assert_eq!(r["setup"]["critical_path"][0]["edge"], "rise");
    assert_eq!(r["setup"]["critical_path"][1]["edge"], "fall");
    assert_eq!(r["hold"]["endpoint"], "port:q");
    // Clock to Q rising. The external output min delay is negative.
    let hold = (43. + 2.5 + 2. * 2.12 - 10. - 10.) * 0.001;
    assert!((r["hold"]["wns_ns"].as_f64().unwrap() - hold).abs() < 1e-10);
}

#[test]
fn late_and_early_checks_are_independent() {
    let (l, b) = example();
    let late = analyze(&l, &b, MODEL, &SDC.replace("2.000", "0.200")).unwrap();
    assert_eq!(late["status"], "FAIL");
    assert!(late["setup"]["tns_ns"].as_f64().unwrap() < 0.);
    assert_eq!(late["setup"]["violations"], 2);
    assert_eq!(late["hold"]["violations"], 0);
    let early = analyze(&l, &b, MODEL, &SDC.replace("-min -0.010", "-min -0.050")).unwrap();
    assert_eq!(early["status"], "FAIL");
    assert_eq!(early["setup"]["violations"], 0);
    assert_eq!(early["hold"]["violations"], 1);
}

#[test]
fn refuse_implicit_constraints_and_bad_tables() {
    let (l, b) = example();
    for bad in [
        SDC.replace("rst", "other"),
        SDC.replace("0.025", "NaN"),
        SDC.replace("0.050", "0.450"),
        format!("{SDC}\nset_false_path -from A"),
        SDC.replace("2.000", "0"),
        SDC.replace("get_ports clk", "get_ports rst"),
        String::new(),
    ] {
        assert!(analyze(&l, &b, MODEL, &bad).is_err());
    }
    let mut bad: Value = serde_json::from_slice(MODEL).unwrap();
    bad["cells"]["INV_X1"]["arcs"][0]["sense"] = json!("positive_unate");
    assert!(analyze(&l, &b, &serde_json::to_vec(&bad).unwrap(), SDC).is_err());
    let mut bad: Value = serde_json::from_slice(MODEL).unwrap();
    bad["cells"]["INV_X1"]["arcs"][0]["rise"]["delay"]["x"] = json!([5, 5]);
    assert!(analyze(&l, &b, &serde_json::to_vec(&bad).unwrap(), SDC).is_err());
}

#[test]
fn reject_combinational_loop_missing_net_and_wrong_build() {
    let (mut l, mut b) = example();
    l["instances"][1]["pins"]["A"] = "d".into();
    assert!(analyze(&l, &b, MODEL, SDC).unwrap_err().contains("cycle"));
    l["instances"][1]["pins"]["A"] = "missing".into();
    assert!(
        analyze(&l, &b, MODEL, SDC)
            .unwrap_err()
            .contains("Undriven")
    );
    let (l, _) = example();
    b["top"] = "other".into();
    assert!(analyze(&l, &b, MODEL, SDC).is_err());
    b["top"] = "example".into();
    b["wires"].as_array_mut().unwrap().pop();
    assert!(analyze(&l, &b, MODEL, SDC).is_err());
}

#[test]
fn out_of_range_load_never_passes() {
    let (l, b) = example();
    let r = analyze(&l, &b, MODEL, &SDC.replace("0.002", "2.000")).unwrap();
    assert_eq!(r["status"], "INCONCLUSIVE");
    assert_eq!(r["max_cap_violations"], 1);
    assert_eq!(r["max_slew_violations"], 1);
    assert!(r["clamped_lookups"].as_u64().unwrap() > 0);
}

#[test]
fn combinational_virtual_clock_and_unsorted_gates() {
    let (mut l, mut b) = example();
    l["inputs"] = json!(["rst"]);
    l["clock"] = Value::Null;
    l["instances"][0] =
        json!({"name":"inv2","kind":"INV","master":"INV_X1","pins":{"A":"d","Y":"q"}});
    b["instances"][1] = json!({"name":"inv2","master":"INV_X1","role":"active"});
    let r = analyze(&l, &b, MODEL, &SDC.replace(" [get_ports clk]", "")).unwrap();
    assert_eq!(r["clock"], "virtual");
    assert_eq!(r["setup"]["endpoints"], 1);
    assert_eq!(r["setup"]["critical_path"][2]["id"], "pin:inv2/Y");
}
