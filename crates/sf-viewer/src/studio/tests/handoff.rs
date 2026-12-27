//! Opt-in end-to-end test. Retain the new build directory for independent replay.
use super::*;

fn click(s: &mut Studio, ctx: &Context, title: &str) {
    let mut frame = |events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280., 980.),
                )),
                events,
                ..Default::default()
            },
            |ctx| s.show(ctx),
        )
    };
    let _ = frame(vec![]);
    let screen = frame(vec![]);
    let pos = screen
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == title => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {title}"));
    for pressed in [true, false] {
        let _ = frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ]);
    }
}

#[test]
#[ignore = "requires an installed CLI, SF_STUDIO_TEST_PROJECT and a new SF_STUDIO_TEST_OUT directory"]
fn route_from_home_to_new_layout() {
    let out = PathBuf::from(std::env::var_os("SF_STUDIO_TEST_OUT").unwrap());
    let project = PathBuf::from(std::env::var_os("SF_STUDIO_TEST_PROJECT").unwrap());
    assert!(out.is_absolute());
    fs::create_dir(&out).unwrap();
    let launch = Launch {
        user_store: Some(out.join("store")),
        ..Default::default()
    };
    let mut s = Studio::start(App::demo(), launch, String::new());
    s.tasks.set_test_output(out.join("runs"));
    let ctx = Context::default();
    // A previous report must never be inherited by the next stream.
    let mut previous = catalog::local(&project);
    previous.review = Some(out.join("previous-result.json"));
    previous.drc = Some(123);
    let name = previous.title.clone();
    s.catalog.items.push(previous);
    click(&mut s, &ctx, &name);
    assert_eq!(s.active.as_ref().unwrap().drc, Some(123));
    click(&mut s, &ctx, "Agent 模式");
    assert!(s.agent);
    click(&mut s, &ctx, "任务编排");
    click(&mut s, &ctx, "运行全部阶段");
    assert!(s.tasks.busy());
    let start = std::time::Instant::now();
    while s.tasks.busy() {
        s.tasks.poll(&ctx);
        assert!(start.elapsed() < Duration::from_secs(300));
        std::thread::sleep(Duration::from_millis(25));
    }
    click(&mut s, &ctx, "验证本轮版图");
    assert_eq!(s.screen, Screen::Verify);
    let p = s.active.as_ref().unwrap();
    assert_eq!(p.drc, None);
    assert_eq!(p.review, None);
    let db = p.db.clone().unwrap();
    assert!(db.starts_with(out.join("runs")));
    assert!(db.join("r4/artifacts/layout.gds").is_file());
    let expected = p.gds_sha256.clone().unwrap();
    click(&mut s, &ctx, "查看版图");
    while s.loading.is_some() {
        s.poll_load(&ctx);
        assert!(start.elapsed() < Duration::from_secs(360));
        std::thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(s.screen, Screen::Editor, "{}", s.message);
    assert!(s.is_current());
    assert_eq!(s.app.source_sha256.as_deref(), Some(expected.as_str()));
    assert!(!s.app.review.open);
    assert_eq!(s.db(), Some(db.as_path()));
    println!("Studio verified new layout {expected} in {}", db.display());
}
