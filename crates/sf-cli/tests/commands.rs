use serde_json::Value;
use std::path::PathBuf;
use std::process::Command;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_siliconforge"))
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/pair.gds")
}

#[test]
fn inspect_emits_machine_readable_summary_without_signoff() {
    let out = cli().arg("inspect").arg(fixture()).output().unwrap();
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["cells"][1]["rectangle_occurrences"], 3);
    assert_eq!(json["verification"]["drc"], "NOT_RUN");
    assert_eq!(json["verification"]["lvs"], "NOT_RUN");
    assert_eq!(json["electrical_semantics"], "Unknown");
}

#[test]
fn unsupported_command_exits_with_error() {
    let out = cli().arg("verification.drc").output().unwrap();
    assert!(!out.status.success());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"], "Unsupported");
}

#[test]
fn cannot_overwrite_existing_output() {
    let dest = std::env::temp_dir().join(format!("sf-test-{}-existing.gds", std::process::id()));
    let sentinel = std::fs::File::create_new(&dest).unwrap();
    drop(sentinel);
    let out = cli()
        .arg("roundtrip")
        .arg(fixture())
        .arg(&dest)
        .output()
        .unwrap();
    let existing = std::fs::read(&dest).unwrap();
    std::fs::remove_file(&dest).unwrap();
    assert!(!out.status.success());
    assert!(existing.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"], "Io");
}

#[test]
fn opt_in_details_show_typed_geometry_and_array_without_flattening() {
    let input = fixture().with_file_name("matrix.gds");
    let output = cli().arg("inspect").arg(&input).output().unwrap();
    assert!(output.status.success());
    let summary: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(summary["cells"][0].get("details").is_none());
    let output = cli()
        .args(["inspect", "--details"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(output.status.success());
    let full: Value = serde_json::from_slice(&output.stdout).unwrap();
    let cells = full["cells"].as_array().unwrap();
    let chip = cells.iter().find(|c| c["name"] == "CHIP").unwrap();
    let tile = cells.iter().find(|c| c["name"] == "TILE").unwrap();
    assert_eq!(chip["local_arrays"], 2);
    assert_eq!(chip["local_placements"], 12);
    assert_eq!(chip["details"]["instances"][0]["array"]["columns"], 3);
    assert_eq!(
        chip["details"]["instances"][0]["transform"]["reflected"],
        true
    );
    assert_eq!(
        tile["details"]["paths"][3]["extensions"],
        serde_json::json!([18, 32])
    );
    assert_eq!(tile["details"]["texts"][0]["string"], "PIN_A");
    assert_eq!(
        tile["details"]["polygons"][0]["vertices"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
}
