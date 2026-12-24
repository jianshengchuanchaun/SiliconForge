use serde_json::Value;
use std::{env, fs, path::Path, process::Command};

fn app() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rtl2gds"))
}

fn ok(cmd: &mut Command) -> Value {
    let output = cmd.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn invalid_inputs_and_missing_tools_do_not_launch_commands() {
    for args in [
        ["plan", "invalid"],
        ["unknown", "inspect"],
        ["inspect", "not-present.gds"],
    ] {
        let output = app().args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let diagnostic: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(diagnostic["error"], "Coordinator");
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let tools = ok(app().arg("--root").arg(&root).arg("tools"));
    assert!(tools["layout"]["selected"].is_null());
    assert!(tools["backend"]["selected"].is_null());
    assert!(
        !app()
            .arg("--root")
            .arg(root)
            .args(["backend", "--help"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn plan_describes_the_existing_siliconforge_project_entry_points() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let plan = ok(app().arg("--root").arg(root).args(["plan", "netlist"]));
    let entry = &plan["implementation"];
    assert_eq!(entry["project_schema"], "siliconforge.implementation.v1");
    assert_eq!(
        entry["cli"],
        serde_json::json!(["siliconforge", "implement", "PROJECT.json", "NEW_RUN_DIR"])
    );
    assert_eq!(
        entry["mcp"],
        serde_json::json!([
            "siliconforge",
            "mcp",
            "--project",
            "PROJECT.json",
            "NEW_RUN_DIR"
        ])
    );
    assert_eq!(entry["signoff"]["drc"], "NOT_RUN");
    assert_eq!(entry["signoff"]["lvs"], "NOT_RUN");
    for id in entry["stages"].as_array().unwrap() {
        let stage = plan["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == *id)
            .unwrap();
        assert_eq!(stage["execution"], "NOT_RUN");
        assert_eq!(stage["capability"], "CLI_MISSING");
    }
    assert_eq!(plan["release_allowed"], false);
}

#[test]
fn plan_is_independent_of_working_directory() {
    let plan = ok(app().current_dir(env::temp_dir()).args(["plan", "gds"]));
    assert_eq!(plan["stages"][0]["id"], "inspect");
    assert_eq!(plan["stages"][3]["id"], "erc");
    assert_eq!(plan["stages"][3]["depends_on"], serde_json::json!(["lvs"]));
    assert_eq!(plan["stages"][4]["id"], "review");
    assert_eq!(
        plan["stages"][4]["depends_on"],
        serde_json::json!(["drc", "lvs", "erc"])
    );
    assert_eq!(plan["release_allowed"], false);
}

#[test]
#[ignore = "Requires a trusted SiliconForge build and public examples in the workspace"]
fn public_layout_round_trip_through_cli() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gds = manifest.join("../../examples/array-core.gds");
    let folder = manifest
        .join("../../target")
        .join(format!("cli demo 包含空格 {}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let copy = folder.join("示例版图.gds");
    fs::copy(&gds, &copy).unwrap();
    let info = ok(app().arg("inspect").arg(&copy));
    let status = ok(app().arg("review-status").arg(&copy));
    let top = info["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["top"] == true)
        .unwrap();
    assert_eq!(top["name"], "ARRAY_CORE");
    assert_eq!(top["rectangle_occurrences"], 807);
    assert_eq!(top["path_occurrences"], 17);
    assert_eq!(top["name"], status["top_cells"][0]);
    assert_eq!(status["release_allowed"], false);
    assert_eq!(fs::read(&gds).unwrap(), fs::read(&copy).unwrap());
    fs::remove_file(copy).unwrap();
    fs::remove_dir(folder).unwrap();
}

#[test]
#[ignore = "Requires a local Rust backend build with the tiny synthetic adder"]
fn synthetic_placement_report_and_def_agree() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest.join("../backend/examples");
    let folder = manifest
        .join("../../target")
        .join(format!("placement smoke {}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let placement = || {
        let mut cmd = app();
        cmd.args(["backend", "run", "--lef"])
            .arg(examples.join("tiny.lef"))
            .arg("--netlist")
            .arg(examples.join("tiny.v"))
            .arg("--out-dir")
            .arg(&folder);
        cmd
    };
    let rejected = placement().args(["--grid", "1x1"]).output().unwrap();
    assert!(!rejected.status.success());
    let report = folder.join("report.json");
    let def = folder.join("placed.def");
    assert!(!report.exists() && !def.exists());
    let response = ok(&mut placement());
    let disk: Value = serde_json::from_slice(&fs::read(&report).unwrap()).unwrap();
    assert_eq!(response, disk);
    assert_eq!(disk["stage"], "placed");
    assert_eq!(disk["legal"], true);
    assert_eq!(disk["routed"], false);
    assert_eq!(disk["instances"], 10);
    assert_eq!(disk["nets"], 15);
    assert!(fs::read_to_string(&def).unwrap().contains("COMPONENTS 10 "));
    fs::remove_file(report).unwrap();
    fs::remove_file(def).unwrap();
    fs::remove_dir(folder).unwrap();
}

#[test]
#[ignore = "Requires a local signal-routing backend and the public tiny example"]
fn routed_handoff_preserves_connectivity_and_verification_state() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let examples = manifest.join("../backend/examples");
    let folder = manifest
        .join("../../target")
        .join(format!("signal route 中文 {}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let response = ok(app()
        .args(["backend", "run", "--lef"])
        .arg(examples.join("tiny.lef"))
        .arg("--netlist")
        .arg(examples.join("tiny.v"))
        .arg("--route")
        .arg(examples.join("route.json"))
        .args(["--grid", "17x2", "--routed-def", "--out-dir"])
        .arg(&folder));
    let read = |file: &str| fs::read(folder.join(file)).unwrap();
    let report: Value = serde_json::from_slice(&read("report.json")).unwrap();
    let layout: Value = serde_json::from_slice(&read("physical.json")).unwrap();
    assert_eq!(response, report);
    assert_eq!(report["stage"], "routed");
    assert_eq!(report["routed_nets"], 15);
    assert_eq!(report["terminal_count"], 38);
    assert_eq!(
        report["verification"],
        serde_json::json!({"drc":"NOT_RUN","lvs":"NOT_RUN"})
    );
    assert_eq!(report["release_allowed"], false);
    assert_eq!(layout["schema"], "siliconforge.physical.v1");
    assert_eq!(layout["top"], "tiny");
    assert_eq!(layout["nets"].as_array().unwrap().len(), 15);
    let routed = String::from_utf8(read("routed.def")).unwrap();
    assert_eq!(routed.matches("+ ROUTED").count(), 15);
    assert!(routed.contains("SF_VIA_1"));
    for name in [
        "placed.def",
        "report.json",
        "physical.json",
        "routed.def",
        "upper_layers.lef",
    ] {
        fs::remove_file(folder.join(name)).unwrap();
    }
    fs::remove_dir(folder).unwrap();
}
