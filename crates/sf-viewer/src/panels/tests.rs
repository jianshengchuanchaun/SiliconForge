use super::*;

fn frame(
    app: &mut App,
    ctx: &Context,
    size: egui::Vec2,
    scale: f32,
    events: Vec<egui::Event>,
) -> (egui::FullOutput, egui::Rect) {
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    let mut canvas = egui::Rect::NOTHING;
    let out = ctx.run(input, |ctx| {
        app.panels(ctx);
        canvas = ctx.available_rect();
    });
    (out, canvas)
}

fn point(out: &egui::FullOutput, label: &str) -> egui::Pos2 {
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                let p = t.pos + t.galley.size() / 2.;
                s.clip_rect.contains(p).then_some(p)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing visible control {label}"))
}

#[test]
fn toolbar_and_sidebar_fit_narrow_and_scaled_windows() {
    for (width, height, scale, dark) in [
        (940., 600., 1., true),
        (1024., 640., 1.25, false),
        (1280., 800., 2., true),
        (1720., 980., 1.5, false),
    ] {
        let mut app = App::demo();
        app.name = "very_long_editable_layout_name_".repeat(25);
        app.snap = 1_000_000;
        let ctx = Context::default();
        theme::Appearance::load(None, Some(dark)).configure(&ctx);
        let size = vec2(width, height);
        let _ = frame(&mut app, &ctx, size, scale, vec![]);
        let (out, rect) = frame(&mut app, &ctx, size, scale, vec![]);
        assert!((ctx.pixels_per_point() - scale).abs() < 0.01);
        assert!(
            rect.width() >= width - 250. && rect.height() >= height - 94.,
            "{rect:?}"
        );
        for name in [
            "新建",
            "保存副本…",
            "选择",
            "测量",
            "捕捉",
            "人工复核",
            "层次与图层",
            "属性",
            "全显",
            "独显",
            "当前单元",
        ] {
            let p = point(&out, name);
            assert!(
                p.x >= 0. && p.x < width && p.y >= 0. && p.y < height,
                "{name} at {p:?}"
            );
        }
    }
}

#[test]
fn layer_badge_counts_hidden_and_filtered_layers_without_changing_the_canvas() {
    let mut app = App::demo();
    app.layers.values_mut().next().unwrap().visible = false;
    let total = app.layers.len().to_string();
    let ctx = Context::default();
    let size = vec2(940., 600.);
    let mut area = None;
    for dark in [false, true] {
        theme::Appearance::load(None, Some(dark)).configure(&ctx);
        for filter in ["", "no-such-layer"] {
            let dock = Dock {
                document: app.name.clone(),
                layer_filter: filter.to_owned(),
                ..Dock::default()
            };
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("sf.layout.dock"), dock));
            let _ = frame(&mut app, &ctx, size, 1., vec![]);
            let (out, rect) = frame(&mut app, &ctx, size, 1., vec![]);
            assert_eq!(*area.get_or_insert(rect), rect);
            if !filter.is_empty() {
                point(&out, "没有匹配的图层");
            }
            let fill = |color| {
                out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.fill == color => Some(r.rect),
                    _ => None,
                })
            };
            let badge = fill(theme::COUNT_BG);
            assert_eq!(badge.is_some(), !dark);
            assert_eq!(fill(theme::SHELL_INK).is_some(), !dark);
            if let Some(badge) = badge {
                assert!(
                    out.shapes
                        .iter()
                        .any(|s| matches!(&s.shape, egui::Shape::Text(t)
                    if t.galley.text() == total && badge.contains(t.pos + t.galley.size() / 2.)))
                );
            }
            assert!(!app.layers.values().next().unwrap().visible);
        }
    }
}

#[test]
fn tool_and_dock_controls_preserve_the_document() {
    let mut app = App::demo();
    let initial = app.editor.document().encode();
    let ctx = Context::default();
    theme::Appearance::load(None, Some(true)).configure(&ctx);
    let size = vec2(1280., 800.);
    let click = |app: &mut App, label: &str| {
        let (out, _) = frame(app, &ctx, size, 1., vec![]);
        let pos = point(&out, label);
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            let _ = frame(app, &ctx, size, 1., events);
        }
    };
    click(&mut app, "测量");
    assert!(app.tool == Tool::Ruler);
    click(&mut app, "独显");
    assert!(
        app.layers
            .iter()
            .all(|(key, s)| s.visible == (*key == app.layer))
    );
    click(&mut app, "全显");
    assert!(app.layers.values().all(|s| s.visible));
    click(&mut app, "层次与图层");
    click(&mut app, "属性");
    let (_, rect) = frame(&mut app, &ctx, size, 1., vec![]);
    assert_eq!(rect.width(), size.x);
    click(&mut app, "浅色模式");
    assert_eq!(
        ctx.data_mut(|d| d.get_temp::<bool>(egui::Id::new("sf.theme.toggle"))),
        Some(true)
    );
    assert_eq!(app.editor.document().encode(), initial);
    assert!(!app.dirty);
}
