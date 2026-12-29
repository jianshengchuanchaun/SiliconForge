use super::*;
use egui::{Event, Key, Modifiers, Pos2, RawInput, Rect};

fn key(key: Key, command: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers {
            ctrl: command,
            command,
            ..Default::default()
        },
    }
}

#[test]
fn keyboard_routes_to_verification_without_starting_a_task() {
    let ctx = Context::default();
    let mut studio = Studio::start(
        App::demo(),
        Launch {
            user_store: Some(
                std::env::temp_dir().join(format!("sf-shell-test-{}", std::process::id())),
            ),
            ..Default::default()
        },
        String::new(),
    );
    studio.appearance.configure(&ctx);
    let frame = |studio: &mut Studio, events: Vec<Event>| {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1210., 780.))),
                events,
                ..Default::default()
            },
            |ctx| studio.show(ctx),
        );
    };
    frame(&mut studio, vec![]);
    frame(&mut studio, vec![key(Key::B, true)]);
    assert_eq!(studio.shell.rail, Some(false));
    frame(&mut studio, vec![key(Key::K, true)]);
    assert!(studio.shell.switcher.visible());
    frame(&mut studio, vec![Event::Text("验证管理器".into())]);
    frame(&mut studio, vec![key(Key::Enter, false)]);
    assert!(!studio.shell.switcher.visible());
    assert!(studio.screen == Screen::Verify);
    assert!(!studio.tasks.busy() && !studio.closure.busy());
}

#[test]
fn filtered_preview_uses_visible_scope() {
    let rtl = Project {
        project: Some("project.json".into()),
        title: "Example".into(),
        ..Default::default()
    };
    let gds = Project {
        gds: Some("design.gds".into()),
        title: "Example 2".into(),
        ..Default::default()
    };
    assert!(home::matches(&rtl, 1, "example"));
    assert!(!home::matches(&rtl, 2, "example"));
    assert!(home::matches(&gds, 2, "example"));
    assert!(!home::matches(&gds, 2, "missing"));
    let mut shell = Shell::default();
    assert!(shell.can_inspect(950.));
    shell.rail = Some(true);
    assert!(!shell.can_inspect(950.));
}

#[test]
fn single_click_keeps_second_row_in_place_until_open() {
    let mut app = Studio::start(
        App::demo(),
        Launch {
            user_store: Some(std::env::temp_dir().join(format!("sf-rows-{}", std::process::id()))),
            ..Default::default()
        },
        String::new(),
    );
    app.catalog.items = ["first", "second", "third"]
        .map(|id| Project {
            id: id.into(),
            title: id.into(),
            ..Default::default()
        })
        .to_vec();
    app.command(Command::Recent(1, false));
    assert_eq!(app.active.as_ref().unwrap().id, "second");
    assert_eq!(app.catalog.items[1].id, "second");
    app.command(Command::Recent(1, true));
    assert_eq!(app.active.as_ref().unwrap().id, "second");
    assert_eq!(app.catalog.items[0].id, "second");
    assert!(app.screen == Screen::Module(Module::Rtl));
}

#[test]
fn light_rail_preserves_the_project_metrics_on_laptops() {
    let mut app = Studio::start(
        App::demo(),
        Launch {
            dark: Some(false),
            user_store: Some(
                std::env::temp_dir().join(format!("sf-rail-test-{}", std::process::id())),
            ),
            ..Default::default()
        },
        String::new(),
    );
    app.catalog.items = vec![Project {
        id: "sample".into(),
        title: "Example".into(),
        ..Default::default()
    }];
    let ctx = Context::default();
    app.appearance.configure(&ctx);
    app.shell.inspector = Some(true);
    for width in [
        940., 1024., 1060., 1070., 1100., 1152., 1280., 1440., 1600., 1920.,
    ] {
        app.shell.rail = Some(width >= 1060.);
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 740.))),
                ..Default::default()
            },
            |ctx| app.show(ctx),
        );
        for label in ["DRC", "LVS", "ERC", "STA", "最近工程预览", "示例工程"] {
            assert!(
                out.shapes
                    .iter()
                    .any(|s| matches!(&s.shape,egui::Shape::Text(t)
                if t.galley.text()==label && s.clip_rect.contains(t.pos+t.galley.size()*0.5))),
                "missing {label} at {width}"
            );
        }
        assert_eq!(chrome::nav_width(width, true, true), 175.);
        assert_eq!(chrome::nav_width(width, false, false), 49.);
    }
}

#[test]
fn focus_boundary_palette_opening_owns_first_paste_and_never_dispatches_underneath() {
    let ctx = Context::default();
    let mut studio = Studio::start(
        App::demo(),
        Launch {
            user_store: Some(
                std::env::temp_dir().join(format!("sf-focus-test-{}", std::process::id())),
            ),
            ..Default::default()
        },
        String::new(),
    );
    studio.appearance.configure(&ctx);
    let draw = |s: &mut Studio, events| {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1150., 720.))),
                events,
                ..Default::default()
            },
            |ctx| s.show(ctx),
        )
    };
    studio.launch(Tool::Agent);
    for _ in 0..2 {
        draw(&mut studio, vec![]);
    }
    draw(&mut studio, vec![Event::Text("打开时序分析".into())]);
    studio.shell.switcher.open();
    let mut release = key(Key::Enter, false);
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    draw(
        &mut studio,
        vec![
            Event::Paste("验证管理器".into()),
            key(Key::Enter, false),
            release,
        ],
    );
    assert!(studio.shell.switcher.visible());
    let out = draw(&mut studio, vec![]);
    assert!(out.shapes.iter().any(
        |shape| matches!(&shape.shape,egui::Shape::Text(t) if t.galley.text()=="打开时序分析")
    ));
    draw(&mut studio, vec![key(Key::Enter, false)]);
    assert!(
        studio.screen == Screen::Verify,
        "palette lost the opening paste or submitted the draft"
    );
    assert!(!studio.shell.switcher.visible());
}
