use super::*;
mod handoff;

fn start(args: &[&str]) -> Studio {
    let (mut launch, _) = Launch::parse(args.iter().map(OsString::from));
    launch.user_store =
        Some(std::env::temp_dir().join(format!("sf-studio-no-store-{}", std::process::id())));
    Studio::start(App::demo(), launch, String::new())
}

#[test]
fn desktop_and_legacy_launch_are_distinct() {
    let (launch, legacy) = Launch::parse(
        [
            "--studio-projects",
            "local.json",
            "--eda-host",
            "operator@host",
        ]
        .map(OsString::from),
    );
    assert!(!launch.direct);
    assert_eq!(launch.manifest, Some("local.json".into()));
    assert_eq!(legacy, ["--eda-host", "operator@host"]);
    let (launch, legacy) = Launch::parse(
        [
            "demo.gds",
            "--pdk",
            "file.json",
            "--design-db",
            "db",
            "--design-object",
            "net:q",
        ]
        .map(OsString::from),
    );
    assert!(launch.direct);
    assert_eq!(launch.db, Some("db".into()));
    assert_eq!(
        legacy,
        [
            "demo.gds",
            "--pdk",
            "file.json",
            "--design-db",
            "db",
            "--design-object",
            "net:q"
        ]
    );
    assert_eq!(start(&[]).screen, Screen::Home);
    assert_eq!(start(&["--studio-agent"]).screen, Screen::Flow);
    assert!(!start(&["--studio-select", "missing"]).message.is_empty());
}
#[test]
fn mode_transitions_keep_flow_and_layout() {
    let mut s = start(&[]);
    s.command(Command::Mode(true));
    assert!(s.agent);
    assert_eq!(s.screen, Screen::Flow);
    s.command(Command::Mode(false));
    assert!(!s.agent);
    assert_eq!(s.screen, Screen::Flow);
    s.command(Command::Launch(Tool::Verify));
    assert_eq!(s.screen, Screen::Verify);
    s.command(Command::Launch(Tool::Layout));
    s.app.dirty = true;
    s.command(Command::Home);
    s.active = Some(Project {
        id: "another".into(),
        ..Default::default()
    });
    s.command(Command::BackToCanvas);
    assert!(s.app.dirty);
    assert!(s.active.is_none());
    assert_eq!(s.screen, Screen::Editor);
}
#[test]
fn all_stage_routes_are_reachable_and_gds_has_no_rtl() {
    let mut s = start(&[]);
    s.active = Some(catalog::local(Path::new("original.gds")));
    for stage in [
        "rtl",
        "synthesis",
        "floorplan",
        "placement",
        "cts",
        "routing",
        "timing",
    ] {
        let tool = interface::named(stage).unwrap();
        s.command(Command::Launch(tool));
        assert!(matches!(s.screen,Screen::Module(m) if Tool::Module(m)==tool));
        assert!(s.project().is_none());
    }
    s.command(Command::Launch(Tool::Agent));
    assert!(s.agent);
    let ctx = Context::default();
    let _ = ctx.run(Default::default(), |ctx| s.show(ctx));
    assert!(!s.tasks.busy());
    assert!(s.tasks.input().is_none());
    assert!(s.project().is_none());
}
#[test]
fn snapshot_mismatch_fails_before_open() {
    let gds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/array-core.gds");
    assert!(prepare(&gds, Some("unrelated")).is_err());
    let prepared = prepare(&gds, Some(&sf_core::sha256::digest(crate::DEMO))).unwrap();
    assert!(!prepared.doc.layout().cells.is_empty());
}
