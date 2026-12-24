use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rtl2gds-backend"));
    command.current_dir(env!("CARGO_MANIFEST_DIR"));
    command
}

struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("命令行 测试-{tag}-{}", std::process::id()));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        binary()
            .args([
                "run",
                "--lef",
                "examples/tiny.lef",
                "--netlist",
                "examples/tiny.v",
                "--out-dir",
            ])
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        for name in [
            "placed.def",
            "report.json",
            "physical.json",
            "routed.def",
            "upper_layers.lef",
            "bad.json",
        ] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn run_repeat_and_failure_preserves_outputs() {
    let dir = Scratch::new("repeat");
    let first = dir.run(&[]);
    assert!(first.status.success(), "{:?}", first.stderr);
    let def = fs::read(dir.0.join("placed.def")).unwrap();
    let report = fs::read(dir.0.join("report.json")).unwrap();
    assert_eq!(first.stdout, report);
    assert_eq!(dir.run(&["--util", "65"]).stdout, report);
    let err = dir.run(&["--grid", "5x7"]);
    assert!(!err.status.success());
    assert!(err.stdout.is_empty());
    assert!(String::from_utf8_lossy(&err.stderr).contains("cannot pack"));
    assert_eq!(fs::read(dir.0.join("placed.def")).unwrap(), def);
    assert_eq!(fs::read(dir.0.join("report.json")).unwrap(), report);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
}

#[test]
fn bad_options_do_not_write_any_files() {
    let dir = Scratch::new("bad");
    for args in [
        &["--util", "0"][..],
        &["--grid", "0x4"],
        &["--grid", "22x1", "--util", "70"],
        &["--grid", "8"],
        &["--lef", "a"],
        &["--bad", "value"],
        &["--util"],
        &["--routed-def"],
        &["--route"],
        &[
            "--route",
            "examples/route.json",
            "--route",
            "examples/route.json",
        ],
    ] {
        let result = dir.run(args);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).starts_with("error:"));
    }
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn output_cannot_overwrite_input() {
    let dir = Scratch::new("alias");
    let path = dir.0.join("placed.def");
    let input = include_bytes!("../examples/tiny.v");
    fs::write(&path, input).unwrap();
    let result = binary()
        .args(["run", "--lef", "examples/tiny.lef", "--netlist"])
        .arg(&path)
        .arg("--out-dir")
        .arg(&dir.0)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("refusing to replace"));
    assert_eq!(fs::read(&path).unwrap(), input);
}

#[test]
fn optional_svg_uses_placed_cell_count() {
    let dir = Scratch::new("svg");
    let out = dir.run(&["--svg"]);
    assert!(out.status.success());
    let svg = fs::read_to_string(dir.0.join("placement.svg")).unwrap();
    assert_eq!(svg.matches("class=\"cell\"").count(), 10);
    assert_eq!(svg.matches("<circle ").count(), 8);
    assert!(svg.contains("u_p0 / XOR2_X1 (400, 1000) N"));
    fs::remove_file(dir.0.join("placement.svg")).unwrap();
}

#[test]
fn route_requires_success_and_a_fresh_directory() {
    let dir = Scratch::new("route");
    let mut tech: serde_json::Value =
        serde_json::from_str(include_str!("../examples/route.json")).unwrap();
    tech["spacing"] = 5000.into();
    let config = dir.0.join("bad.json");
    fs::write(&config, tech.to_string()).unwrap();
    let failed = dir.run(&["--route", config.to_str().unwrap()]);
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("no legal path"));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    assert!(!dir
        .run(&["--route", "examples/route.json"])
        .status
        .success());
    fs::remove_file(config).unwrap();
    let success = dir.run(&["--route", "examples/route.json"]);
    assert!(success.status.success(), "{:?}", success.stderr);
    assert_eq!(success.stdout, fs::read(dir.0.join("report.json")).unwrap());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    let physical = fs::read(dir.0.join("physical.json")).unwrap();
    assert!(!dir.run(&[]).status.success());
    assert!(!dir
        .run(&["--route", "examples/route.json"])
        .status
        .success());
    assert_eq!(physical, fs::read(dir.0.join("physical.json")).unwrap());
    assert_eq!(success.stdout, fs::read(dir.0.join("report.json")).unwrap());
}

#[test]
fn routed_def_adds_vias_without_changing_the_placement() {
    let dir = Scratch::new("routed-def");
    let run = dir.run(&[
        "--route",
        "examples/route.json",
        "--routed-def",
        "--grid",
        "17x2",
    ]);
    assert!(run.status.success(), "{:?}", run.stderr);
    let original = fs::read_to_string(dir.0.join("placed.def")).unwrap();
    let routed = fs::read_to_string(dir.0.join("routed.def")).unwrap();
    let extension = fs::read_to_string(dir.0.join("upper_layers.lef")).unwrap();
    assert!(extension.contains("LAYER V2"));
    assert!(extension.contains("LAYER M3"));
    assert!(!extension.contains("LAYER M1"));
    assert!(!original.contains("+ ROUTED"));
    assert_eq!(
        original
            .split_once("COMPONENTS")
            .unwrap()
            .1
            .split_once("NETS")
            .unwrap()
            .0,
        routed
            .split_once("COMPONENTS")
            .unwrap()
            .1
            .split_once("NETS")
            .unwrap()
            .0
    );
    assert_eq!(routed.matches("+ ROUTED").count(), 15);
    assert_eq!(routed.matches(") SF_VIA_0").count(), 17);
    assert_eq!(routed.matches(") SF_VIA_1").count(), 2);
    assert!(routed.contains("VIAS 2 ;"));
}

#[test]
fn version_help_and_exit_codes() {
    let version = binary().arg("--version").output().unwrap();
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains(env!("CARGO_PKG_VERSION")));
    assert!(binary().arg("--help").output().unwrap().status.success());
    assert!(!binary().output().unwrap().status.success());
}
