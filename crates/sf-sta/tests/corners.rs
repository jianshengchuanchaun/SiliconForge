//! Synthetic paired clock inverters, pi sections and one positive-edge capture.
use serde_json::{Value, json};
use sf_sta::analyze_corners;
const DEMO: &[u8] = include_bytes!("../../../examples/sta/demo.json");
const SDC: &str = include_str!("../../../examples/sta/counter8.sdc");

fn fixture() -> (Value, Value, Value) {
    let design = json!({
        "top":"demo","mapped_sha256":"1".repeat(64),"clock":"clk","inputs":["rst","clk"],"outputs":["q"],
        "instances":[
        {"name":"ff","kind":"DFF","master":"DFF_X1","pins":{"D":"d","CK":"cp","Q":"q"}},
        {"name":"inv","kind":"INV","master":"INV_X1","pins":{"A":"rst","Y":"d"}},
        {"name":"p","kind":"INV","master":"INV_X1","pins":{"A":"cn","Y":"cp"}},
        {"name":"n","kind":"INV","master":"INV_X1","pins":{"A":"clk","Y":"cn"}}]
    });
    let mut build = json!({"top":"demo","mapped_sha256":"1".repeat(64),"dbu_per_micron":1000,
        "instances":[],"wires":[],"labels":[],"pin_access":[]});
    for gate in design["instances"].as_array().unwrap() {
        build["instances"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":gate["name"],"master":gate["master"],"role":"active"}));
    }
    for (k, net) in ["clk", "cn", "cp", "rst", "d", "q"].iter().enumerate() {
        let y = 2000 * (k as i32 + 1);
        build["wires"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"trunk","layer":[7,0],"net":net,"rect":[0,y-50,1200,y+50]}));
        if matches!(*net, "clk" | "rst" | "q") {
            let x = if *net == "q" { 1000 } else { 200 };
            build["labels"]
                .as_array_mut()
                .unwrap()
                .push(json!({"text":net,"layer":[7,20],"at":[x,y]}));
        }
        for g in design["instances"].as_array().unwrap() {
            for (pin, n) in g["pins"].as_object().unwrap() {
                if n != net {
                    continue;
                }
                let x = if matches!(pin.as_str(), "Y" | "Q") {
                    200
                } else {
                    1000
                };
                build["pin_access"].as_array_mut().unwrap().push(json!({"instance":g["name"],"pin":pin,"net":net,"at":[x,y-1000],"column":x,"layer":[3,0]}));
                let wires = build["wires"].as_array_mut().unwrap();
                wires.push(
                    json!({"net":net,"layer":[5,0],"kind":"escape","rect":[x-50,y-1050,x+50,y+50]}),
                );
                for (layer, v) in [(4, y - 1000), (6, y)] {
                    wires.push(json!({"net":net,"layer":[layer,0],"kind":"via","rect":[x-20,v-20,x+20,v+20]}));
                }
            }
        }
    }
    let normal: Value = serde_json::from_slice(DEMO).unwrap();
    let mut slow = normal.clone();
    slow["corner"] = "synthetic_slow".into();
    for arc in slow["cells"]["DFF_X1"]["arcs"].as_array_mut().unwrap() {
        for edge in ["rise", "fall"] {
            for point in arc[edge]["delay"]["values"].as_array_mut().unwrap() {
                *point = json!(point.as_f64().unwrap() + 100.);
            }
        }
    }
    let bundle = json!({"schema":"siliconforge.sta-corners.v1","corners":[normal,slow],"rc":{
        "metals":[1,3,5,7],"vias":[2,4,6],"sheet_ohm":[1,2,3],"via_ohm":[2,4,6],"wire_ff_per_um":[1,1,2],
        "source_sha256":"a".repeat(64),"capacitance_sha256":"b".repeat(64),"capacitance_source":"synthetic"
    }});
    (design, build, bundle)
}
fn close(v: &Value, want: f64) {
    assert!((v.as_f64().unwrap() - want).abs() < 1e-10, "{v} != {want}");
}
fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

#[test]
fn propagated_clock_and_analytic_pi_tree_match_spef() {
    let (d, b, m) = fixture();
    let s = analyze_corners(&d, &b, &bytes(&m), SDC).unwrap();
    assert_eq!(s["status"], "PASS");
    assert_eq!(s["setup"]["corner"], "synthetic_slow");
    assert_eq!(s["hold"]["corner"], "DEMO_SYNTHETIC");
    assert_eq!(s["clock_tree"]["sinks"], 1);
    assert_eq!(s["clock_tree"]["skew_ns"], 0.);
    assert_eq!(s["setup"]["critical_path"][1]["id"], "pin:n/Y");
    assert_eq!(s["setup"]["critical_path"][2]["id"], "pin:p/Y");
    assert_eq!(s["hold"]["endpoint"], "pin:ff/D");
    close(
        &s["hold"]["capture_ns"],
        s["clock_tree"]["latency_max_ns"].as_f64().unwrap(),
    );
    let rc = &s["parasitics"];
    assert_eq!(rc["nets"], 6);
    assert_eq!(rc["sections"], 15);
    // Six trunks of 1.2 um with 0.8 um between taps, nine drops of 1.1 um.
    close(&rc["total_cap_ff"], 6. * 1.2 * 2. + 9. * 1.1);
    close(&rc["total_res_ohm"], 6. * 24. + 9. * 30.);
    // At the trunk tap, half the span cap, overhang, entire drop and pin.
    let tau = (24. * (0.8 + 0.4 + 1.1 + 0.5) + 30. * (0.55 + 0.5)) * 1e-6;
    close(&s["input_loads"]["clk"]["max_wire_delay_ns"], tau);
    close(&s["setup"]["critical_path"][1]["wire_delay_ns"], tau);
    let text = s["spef"].as_str().unwrap();
    assert_eq!(rc["spef_sha256"], sf_core::sha256::digest(text.as_bytes()));
    assert!(text.contains("*I ff:CK I"));
    assert!(text.contains("*D_NET clk 3.5000000000")); // no Liberty pin cap in SPEF
    assert_eq!(text.matches("*END\n").count(), 6);
    assert_eq!(s["release_allowed"], false);
}
#[test]
fn invalid_or_ambiguous_geometry_and_clock_are_rejected() {
    let (mut d, b, m) = fixture();
    let mut invalid = b.clone();
    invalid["labels"][0]["at"][0] = 2000.into();
    assert!(analyze_corners(&d, &invalid, &bytes(&m), SDC).is_err());
    let mut invalid = b.clone();
    invalid["wires"].as_array_mut().unwrap().pop();
    assert!(analyze_corners(&d, &invalid, &bytes(&m), SDC).is_err());
    let mut invalid = b.clone();
    invalid["pin_access"][0]["net"] = "unrelated".into();
    assert!(analyze_corners(&d, &invalid, &bytes(&m), SDC).is_err());
    let mut invalid = m.clone();
    invalid["corners"][1]["corner"] = m["corners"][0]["corner"].clone();
    assert!(analyze_corners(&d, &b, &bytes(&invalid), SDC).is_err());
    d["instances"][0]["pins"]["CK"] = "cn".into();
    assert!(
        analyze_corners(&d, &b, &bytes(&m), SDC)
            .unwrap_err()
            .contains("positive-phase")
    );
}
#[test]
fn one_out_of_range_corner_blocks_aggregate_pass() {
    let (d, b, mut m) = fixture();
    m["corners"][1]["cells"]["INV_X1"]["arcs"][0]["rise"]["delay"]["y"][0] = 10.into();
    let s = analyze_corners(&d, &b, &bytes(&m), SDC).unwrap();
    assert_eq!(s["corners"][0]["status"], "PASS");
    assert_eq!(s["status"], "INCONCLUSIVE");
    assert_eq!(s["clamp_details"][0]["axis"], "load_ff");
    assert_eq!(s["clamp_details"][0]["side"], "below");
    let s = analyze_corners(&d, &b, &bytes(&m), &SDC.replace("0.002", "2.000")).unwrap();
    assert!(
        s["clamp_details"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["axis"] == "load_ff" && i["side"] == "above" && i["id"] == "pin:ff/Q")
    );
}
#[test]
fn hold_eco_reports_all_slacks_without_changing_sdc_or_sta() {
    let (d, mut b, m) = fixture();
    let a = analyze_corners(&d, &b, &bytes(&m), SDC).unwrap();
    let mut x = sf_sta::analyze_for_hold_eco(&d, &b, &bytes(&m), SDC, None).unwrap();
    for c in x["corners"].as_array_mut().unwrap() {
        let detail = c["hold"]
            .as_object_mut()
            .unwrap()
            .remove("endpoint_slacks")
            .unwrap();
        assert_eq!(detail.as_array().unwrap().len(), 2);
        let ff = &detail[0];
        assert_eq!(ff["id"], "pin:ff/D");
        assert_eq!(ff["net"], "d");
        assert_eq!(ff["driver"], "pin:inv/Y");
        close(
            &ff["slack_ps"],
            c["hold"]["wns_ns"].as_f64().unwrap() * 1000.,
        );
    }
    x["hold"].as_object_mut().unwrap().remove("endpoint_slacks");
    assert_eq!(a, x);
    assert!(
        sf_sta::analyze_for_hold_eco(&d, &b, &bytes(&m), SDC, Some(Default::default())).is_err()
    );
    let trunk = b["wires"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|w| w["kind"] == "trunk" && w["net"] == "d")
        .unwrap();
    trunk["rect"][2] = 2200.into();
    let e = analyze_corners(&d, &b, &bytes(&m), SDC).unwrap();
    close(
        &e["parasitics"]["total_cap_ff"],
        a["parasitics"]["total_cap_ff"].as_f64().unwrap() + 2.,
    );
    assert_ne!(e["spef"], a["spef"]);
}

fn fill_caps(b: &Value) -> sf_sta::WireCaps {
    b["wires"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["kind"] != "via")
        .map(|w| {
            let key = (
                w["net"].as_str().unwrap().to_string(),
                w["kind"].as_str().unwrap().to_string(),
                serde_json::from_value(w["layer"].clone()).unwrap(),
                serde_json::from_value(w["rect"].clone()).unwrap(),
            );
            (key, 0.01)
        })
        .collect()
}

const GOAL: sf_sta::mcmm::Targets = sf_sta::mcmm::Targets {
    hold_ps: 0.,
    setup_ns: 0.,
};

#[test]
fn mcmm_clock_stress_preserves_functional_analysis_and_all_corners() {
    let (d, b, m) = fixture();
    let fill = fill_caps(&b);
    let expected = sf_sta::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill.clone()).unwrap();
    let (actual, matrix) =
        sf_sta::mcmm::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill, GOAL).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        matrix["functional"]["sdc_sha256"],
        sf_core::sha256::digest(SDC.as_bytes())
    );
    assert_eq!(matrix["scenario_count"], 4);
    assert_eq!(matrix["distinct_rc_networks"], 1);
    assert_eq!(matrix["release_allowed"], false);
    assert_eq!(matrix["target_met"], false);
    assert_eq!(matrix["status"], "INCONCLUSIVE"); // synthetic NLDM
    assert!(
        matrix["review_reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("SYNTHETIC_LIBRARY"))
    );
    assert_eq!(matrix["worst_hold"]["mode"], "functional");
    assert_eq!(matrix["worst_setup"]["mode"], "stress");
    close(&matrix["stress"]["period_ns"], 1.95);
    let rows = matrix["scenarios"].as_array().unwrap();
    for (a, b) in rows[..2].iter().zip(&rows[2..]) {
        assert_eq!(a["corner"], b["corner"]);
        assert_eq!(a["hold_ps"], b["hold_ps"]);
        assert_eq!(a["spef_sha256"], b["spef_sha256"]);
        close(&b["setup_ns"], a["setup_ns"].as_f64().unwrap() - 0.05);
    }
}

#[test]
fn mcmm_rejects_missing_corners_repeated_modes_and_bad_limits() {
    let (d, b, mut m) = fixture();
    let fill = fill_caps(&b);
    let bad = sf_sta::mcmm::Targets {
        hold_ps: f64::NAN,
        ..GOAL
    };
    assert!(sf_sta::mcmm::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill.clone(), bad).is_err());
    assert!(sf_sta::mcmm::paired_after_fill(&d, &b, &bytes(&m), [SDC, SDC], &fill, GOAL).is_err());
    let equivalent = SDC.replace("2.000 ", "2.000000    ");
    assert_ne!(equivalent, SDC);
    assert!(
        sf_sta::mcmm::paired_after_fill(&d, &b, &bytes(&m), [SDC, &equivalent], &fill, GOAL)
            .is_err()
    );
    m["corners"].as_array_mut().unwrap().pop();
    assert!(sf_sta::mcmm::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill, GOAL).is_err());
}

#[test]
fn mcmm_recalculates_explicit_mode_and_rejects_electrical_overflow() {
    let (d, b, m) = fixture();
    let fill = fill_caps(&b);
    let hold = SDC.replace("-hold 0.010", "-hold 0.030");
    let (_, r) =
        sf_sta::mcmm::paired_after_fill(&d, &b, &bytes(&m), [SDC, &hold], &fill, GOAL).unwrap();
    assert_eq!(r["generated_stress"], false);
    assert_eq!(r["worst_hold"]["mode"], "alternate");
    close(
        &r["hold_ps"],
        r["functional"]["hold_ps"].as_f64().unwrap() - 20.,
    );
    let heavy = SDC.replace("0.002", "2.000");
    let (_, r) =
        sf_sta::mcmm::paired_after_fill(&d, &b, &bytes(&m), [SDC, &heavy], &fill, GOAL).unwrap();
    assert_eq!(r["target_met"], false);
    assert_eq!(r["alternate"]["status"], "INCONCLUSIVE");
    assert!(r["limits"]["clamped_lookups"].as_u64().unwrap() > 0);
    assert!(
        r["review_reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("ELECTRICAL_OR_TABLE_LIMIT"))
    );
}

#[test]
fn mcmm_spef_replay_is_never_an_external_qualification() {
    let (d, b, m) = fixture();
    let t = analyze_corners(&d, &b, &bytes(&m), SDC).unwrap();
    let content = t["spef"].as_str().unwrap().as_bytes();
    let mut inputs: std::collections::BTreeMap<String, Vec<u8>> = t["corners"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["corner"].as_str().unwrap().to_owned(), content.to_vec()))
        .collect();
    let (functional, r) =
        sf_sta::mcmm::analyze_spef(&d, &b, &bytes(&m), SDC, &inputs, GOAL).unwrap();
    assert_eq!(
        functional,
        sf_sta::analyze_spef(&d, &b, &bytes(&m), SDC, &inputs).unwrap()
    );
    assert_eq!(r["target_met"], false);
    assert_eq!(r["status"], "INCONCLUSIVE");
    for reason in ["INTERNAL_SPEF_REPLAY", "REUSED_RC_NETWORK"] {
        assert!(
            r["review_reasons"]
                .as_array()
                .unwrap()
                .contains(&json!(reason))
        );
    }
    inputs.pop_first();
    assert!(sf_sta::mcmm::analyze_spef(&d, &b, &bytes(&m), SDC, &inputs, GOAL).is_err());
}

#[test]
fn mcmm_deficit_counts_use_unrounded_slack_and_include_stress() {
    let (d, b, m) = fixture();
    let fill = fill_caps(&b);
    let base = sf_sta::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill.clone()).unwrap();
    let exact = sf_sta::mcmm::Targets {
        hold_ps: base["hold"]["wns_ns"].as_f64().unwrap() * 1000.,
        setup_ns: base["setup"]["wns_ns"].as_f64().unwrap(),
    };
    let (_, r) =
        sf_sta::mcmm::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill.clone(), exact).unwrap();
    let rows = r["scenarios"].as_array().unwrap();
    assert!(rows.iter().all(|s| s["hold_below_target"] == 0));
    assert!(rows[..2].iter().all(|s| s["setup_below_target"] == 0));
    assert!(rows[2..].iter().any(|s| s["setup_below_target"] != 0));
    let higher = sf_sta::mcmm::Targets {
        hold_ps: exact.hold_ps + 1e-8,
        ..exact
    };
    let (_, r) = sf_sta::mcmm::analyze_after_fill(&d, &b, &bytes(&m), SDC, fill, higher).unwrap();
    assert!(
        r["scenarios"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["hold_below_target"] != 0)
    );
}
