//! Optional integration with an existing build and a private NLDM bundle.
use serde_json::Value;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires SF_STA_REPLAY trial directory with db and postfill siblings"]
fn replay_postfill_spef() {
    let root = PathBuf::from(env::var_os("SF_STA_REPLAY").unwrap());
    let data = |p: &str| fs::read(root.join(p)).unwrap();
    let read = |p: &str| serde_json::from_slice::<Value>(&data(p)).unwrap();
    let original = read("postfill/timing.json");
    let lib = data("db/r0/timing-library.json");
    let sdc = fs::read_to_string(root.join("db/r0/constraints.sdc")).unwrap();
    let spef = data("postfill/postfill.spef");
    assert_eq!(
        sf_core::sha256::digest(&spef),
        original["parasitics"]["spef_sha256"]
    );
    let corners = original["corners"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["corner"].as_str().unwrap().to_owned(), spef.clone()))
        .collect();
    let result = sf_sta::analyze_spef(
        &read("db/r4/artifacts/synth.json"),
        &read("db/r4/artifacts/build.json"),
        &lib,
        &sdc,
        &corners,
    )
    .unwrap();
    assert_eq!(result["status"], "INCONCLUSIVE");
    assert_eq!(result["timing_status"], original["status"]);
    assert_eq!(result["release_allowed"], false);
    assert_eq!(result["parasitics"]["coverage_pct"], 100);
    assert_eq!(result["parasitics"]["distinct_networks"], 1);
    assert_eq!(result["parasitics"]["nets"], original["timed_nets"]);
    for key in ["mapped_sha256", "library_sha256", "sdc_sha256", "top"] {
        assert_eq!(result[key], original[key]);
    }
    for (a, b) in original["corners"]
        .as_array()
        .unwrap()
        .iter()
        .zip(result["corners"].as_array().unwrap())
    {
        assert_eq!(b["parasitics"]["internal_export"], true);
        assert_eq!(b["corner"], a["corner"]);
        assert_eq!(b["timing_status"], a["status"]);
        for mode in ["setup", "hold"] {
            for key in ["violations", "endpoints", "endpoint", "startpoint"] {
                assert_eq!(b[mode][key], a[mode][key]);
            }
            let delta =
                (b[mode]["wns_ns"].as_f64().unwrap() - a[mode]["wns_ns"].as_f64().unwrap()).abs();
            println!(
                "{mode} WNS {} ns, roundtrip delta {delta:e} ns",
                b[mode]["wns_ns"]
            );
            assert!(delta < 1e-8);
        }
    }
    println!("{} {}", result["parasitics"], result["review_reasons"]);
}

#[test]
#[ignore = "requires SF_STA_CASES JSON, a list of [build directory, NLDM file, SDC file]"]
fn local_builds() {
    let cases: Vec<[PathBuf; 3]> =
        serde_json::from_str(&env::var("SF_STA_CASES").unwrap()).unwrap();
    assert!(!cases.is_empty());
    for [root, nldm, sdc] in cases {
        let read =
            |file| serde_json::from_slice::<Value>(&fs::read(root.join(file)).unwrap()).unwrap();
        let (synth, build) = if root.join("state.json").is_file() {
            let state = read("state.json");
            (state["synth"].clone(), state["build"].clone())
        } else {
            (read("synth.json"), read("build.json"))
        };
        let s = sf_sta::analyze_corners(
            &synth,
            &build,
            &fs::read(nldm).unwrap(),
            &fs::read_to_string(sdc).unwrap(),
        )
        .unwrap();
        assert_eq!(s["release_allowed"], false);
        if let Some(corners) = s["corners"].as_array() {
            println!("{} RC {}", s["top"], s["parasitics"]);
            for c in corners {
                let mut count = std::collections::BTreeMap::new();
                for x in c["clamp_details"].as_array().unwrap() {
                    let key = (
                        x["net"].as_str().unwrap(),
                        x["axis"].as_str().unwrap(),
                        x["side"].as_str().unwrap(),
                    );
                    *count.entry(key).or_insert(0) += x["hits"].as_u64().unwrap();
                }
                println!("clamp detail {:?} first {}", count, c["clamp_details"][0]);
                println!(
                    "{} setup={} hold={} clamp={} max_ff={} max_slew={} skew={}",
                    c["corner"],
                    c["setup"]["wns_ns"],
                    c["hold"]["wns_ns"],
                    c["clamped_lookups"],
                    c["max_cap_violations"],
                    c["max_slew_violations"],
                    c["clock_tree"]["skew_ns"]
                );
            }
        }
        for p in ["clk", "rst", "op0", "op1"] {
            if !s["input_loads"][p].is_null() {
                println!("{p}:{}", s["input_loads"][p]);
            }
        }
        println!(
            "hold start={} capture={} failures={}",
            s["hold"]["startpoint"], s["hold"]["capture_ns"], s["hold"]["violating_endpoints"]
        );
        let index_path = if root.join("state.json").is_file() {
            root.join("index.json")
        } else {
            root.parent().unwrap().join("db/r4/index.json")
        };
        let index = index_path
            .is_file()
            .then(|| serde_json::from_slice::<Value>(&fs::read(&index_path).unwrap()).unwrap());
        if let Some(idx) = &index {
            assert_eq!(idx["mapped_sha256"], s["mapped_sha256"]);
            for field in ["overloaded_pins_ff", "slow_pins_ps"] {
                for (id, item) in s[field].as_object().unwrap() {
                    assert_eq!(idx["objects"][id]["kind"], "pin");
                    assert_eq!(idx["objects"][id]["net"], item["net"]);
                }
            }
        }
        for field in ["overloaded_pins_ff", "slow_pins_ps"] {
            if let Some((pin, item)) = s[field].as_object().unwrap().iter().next() {
                println!(
                    "{} {} {} {} {}",
                    field, pin, item["net"], item["value"], item["limit"]
                );
            }
        }
        assert!(s["lookups"].as_u64().unwrap() > 0);
        println!(
            "{} {} clamp={} max_ff={} max_slew={} wire_um={}",
            s["top"],
            s["status"],
            s["clamped_lookups"],
            s["max_cap_violations"],
            s["max_slew_violations"],
            s["total_wire_um"]
        );
        for check in ["setup", "hold"] {
            let c = &s[check];
            let path = c["critical_path"].as_array().unwrap();
            if let Some(idx) = &index {
                for obj in path {
                    let id = obj["id"].as_str().unwrap();
                    let net = format!("net:{}", obj["net"].as_str().unwrap());
                    let object = &idx["objects"][id];
                    assert!(
                        matches!(object["kind"].as_str(), Some("port" | "pin")),
                        "{id}"
                    );
                    assert!(
                        object["links"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|x| x == &net),
                        "{id} -> {net}"
                    );
                }
                println!("Verified {} {check} IDs and networks.", path.len());
            }
            let sum = path
                .iter()
                .map(|v| v["increment_ns"].as_f64().unwrap())
                .sum::<f64>();
            assert!((sum - c["arrival_ns"].as_f64().unwrap()).abs() < 1e-8);
            println!(
                "{} arrival={} required={} WNS={} TNS={} endpoint={} fail={}/{} stages={}",
                check,
                c["arrival_ns"],
                c["required_ns"],
                c["wns_ns"],
                c["tns_ns"],
                c["endpoint"],
                c["violations"],
                c["endpoints"],
                path.len()
            );
        }
    }
}
