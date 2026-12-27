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

#[test]
#[ignore = "requires a local catalog with repaired designs and a matching GDS"]
fn replay_verification_camera() {
    let path = std::env::var("SF_STUDIO_REPLAY_PROJECTS").unwrap();
    let id = std::env::var("SF_STUDIO_REPLAY_DESIGN").unwrap();
    let mut studio = start(&[
        "--studio-projects",
        &path,
        "--studio-select",
        &id,
        "--studio-module",
        "verify",
    ]);
    let item = studio.active.clone().unwrap();
    let layout = item.gds.clone().unwrap();
    let data = prepare(&layout, item.gds_sha256.as_deref()).unwrap();
    let sha = data.sha.clone();
    studio.replace(Some((layout, data)));
    let view = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(920., 720.));
    for case in ["wrong-gate", "swap-outputs", "missing-via"] {
        let dir = item
            .db
            .as_ref()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("diagnostic-{case}"));
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        let r = &report["findings"][0];
        let [x, y, right, top]: [i64; 4] = serde_json::from_value(r["bbox_dbu"].clone()).unwrap();
        let request = serde_json::json!({"top":report["top"],"label":r["instance"],"bbox_dbu":r["bbox_dbu"],
            "dbu_per_micron":r["dbu_per_micron"],"layout_sha256":report["restream"]["layout_sha256"],"checked_sha256":item.gds_sha256});
        assert!(request["layout_sha256"] == sha || request["checked_sha256"] == sha);
        studio.activate(Tool::Layout, Some(request.to_string()));
        let app = &mut studio.app;
        let mut probe = app
            .probe
            .take()
            .unwrap_or_else(|| panic!("{} {:?}", case, app.error));
        probe.focus(view, &mut app.camera);
        assert_eq!(
            app.camera.center,
            [(x + right) as f64 / 2., (y + top) as f64 / 2.]
        );
        assert!(app.camera.zoom.is_finite() && app.camera.zoom > 0.);
        eprintln!(
            "{case} center={:?} zoom={}",
            app.camera.center, app.camera.zoom
        );
    }
}
