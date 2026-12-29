use super::*;
use egui::{Event, Key, Modifiers, RawInput, Rect, vec2};

fn start() -> Studio {
    Studio::start(
        App::demo(),
        Launch {
            user_store: Some(
                std::env::temp_dir().join(format!("sf-dialog-{}", std::process::id())),
            ),
            ..Default::default()
        },
        String::new(),
    )
}
fn frame(s: &mut Studio, ctx: &Context, w: f32, h: f32, events: Vec<Event>) -> egui::FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h))),
            events,
            ..Default::default()
        },
        |ctx| s.show(ctx),
    )
}
fn key(key: Key, ctrl: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers {
            ctrl,
            command: ctrl,
            ..Default::default()
        },
    }
}
fn release(keycode: Key, ctrl: bool) -> Event {
    let mut event = key(keycode, ctrl);
    if let Event::Key { pressed, .. } = &mut event {
        *pressed = false;
    }
    event
}
#[test]
fn typed_navigation_and_project_isolation() {
    let mut s = start();
    let c = Context::default();
    s.appearance.configure(&c);
    s.launch(Tool::Agent);
    assert!(s.chat_center());
    s.chat.focus = true;
    frame(&mut s, &c, 1280., 800., vec![]);
    frame(
        &mut s,
        &c,
        1280.,
        800.,
        vec![Event::Text("打开验证管理器".into())],
    );
    frame(&mut s, &c, 1280., 800., vec![key(Key::Enter, false)]);
    assert_eq!(s.screen, Screen::Verify);
    assert!(s.chat.open);
    assert!(matches!(s.chat.history[0].result, Some(Ok(_))));
    frame(&mut s, &c, 1280., 800., vec![key(Key::J, true)]);
    assert!(!s.chat.open);
    frame(&mut s, &c, 1280., 800., vec![release(Key::J, true)]);
    frame(&mut s, &c, 1280., 800., vec![key(Key::J, true)]);
    assert!(s.chat.open);
    s.chat.draft = "private-draft".to_string();
    s.active = Some(Project {
        id: "new".into(),
        ..Default::default()
    });
    frame(&mut s, &c, 1280., 800., vec![]);
    assert!(s.chat.history.is_empty() && s.chat.draft.is_empty());
    assert!(!s.tasks.busy());
}
#[test]
fn check_model_and_authority() {
    let mut s = start();
    let ctx = Context::default();
    s.launch(Tool::Agent);
    s.submit(&ctx, "从 RTL 到 GDS".into());
    assert!(s.chat.history[0].result.as_ref().unwrap().is_err());
    assert!(s.model_reply("HOLD\nRUN").unwrap().contains("未调用工具"));
    assert!(s.chat_center());
    assert!(!s.tasks.busy());
    let (tx, rx) = mpsc::channel();
    tx.send(Ok("VERIFY".into())).unwrap();
    let generation = s.tasks.chat_generation();
    assert!(
        s.poll_chat(&ctx, Pending::Model("rtl", generation, rx))
            .is_err()
    );
    assert!(s.chat_center());
    // An old failed task is not the source of a new model action.
    assert!(s.model_reply("VERIFY").is_err());
    add_model_question(&mut s, "帮我调出验证管理器");
    s.model_reply("VERIFY").unwrap();
    assert_eq!(s.screen, Screen::Verify);
    s.submit(&ctx, "删除所有文件".into());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .is_err()
    );
    assert!(!s.tasks.busy());
}
#[test]
fn all_starters_parse_and_composer_remains_in_view() {
    for code in [
        "home",
        "agent",
        "rtl",
        "synthesis",
        "floorplan",
        "placement",
        "routing",
        "cts",
        "timing",
        "verify",
        "layout",
        "flow",
        "db",
        "pdk",
        "review",
        "closure",
        "assistant",
        "netlist",
        "row",
        "rtl-flow",
    ] {
        for q in examples(code) {
            assert!(dialog::parse(q).is_some(), "{code} {q}")
        }
    }
    let mut s = start();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    s.screen = Screen::Verify;
    s.chat.open = true;
    s.chat_bind();
    s.submit(&ctx, "帮助".into());
    for (w, h) in [(940., 600.), (1024., 640.), (1280., 800.), (1710., 960.)] {
        for dpi in [1., 1.25, 1.5, 2.] {
            ctx.set_pixels_per_point(dpi);
            frame(&mut s, &ctx, w, h, vec![]);
            let out = frame(&mut s, &ctx, w, h, vec![]);
            assert!(out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="本地 Agent"&&s.clip_rect.contains(t.pos+t.galley.size()*0.5)&&t.pos.y+t.galley.size().y<h-24.)),"{w} {h} {dpi}");
        }
    }
}
#[test]
fn view_changes_only() {
    let mut s = start();
    s.screen = Screen::Editor;
    let ctx = Context::default();
    let grid = s.app.grid;
    s.submit(&ctx, "切换网格".into());
    assert_ne!(grid, s.app.grid);
    s.submit(&ctx, "不要切换网格".into());
    assert_ne!(grid, s.app.grid);
    let before = s.app.camera.zoom;
    s.submit(&ctx, "放大版图".into());
    assert!(s.app.camera.zoom > before);
    assert!(!s.app.dirty);
}

#[test]
fn chat_jump_preserves_composer_and_draft() {
    let mut s = start();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json");
    s.active = Some(catalog::local(&p));
    s.screen = Screen::Module(Module::Rtl);
    s.chat.open = true;
    let limit = Instant::now();
    while !s.workspace.chat_ready(s.project(), s.db()) {
        frame(&mut s, &ctx, 1280., 800., vec![]);
        assert!(limit.elapsed() < Duration::from_secs(6));
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(
        &mut s,
        &ctx,
        1280.,
        800.,
        vec![Event::Text("跳到第 2 行".into())],
    );
    frame(&mut s, &ctx, 1280., 800., vec![key(Key::Enter, false)]);
    frame(&mut s, &ctx, 1280., 800., vec![]);
    let out = frame(
        &mut s,
        &ctx,
        1280.,
        800.,
        vec![Event::Text("检查语法".into())],
    );
    assert!(!s.workspace.has_drafts());
    assert_eq!(s.chat.draft, "检查语法");
    assert!(out.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Text(t) if t.galley.text().contains("第 2 行，第"))));
}

#[test]
fn sequence_requires_each_consent_and_stops_on_failure() {
    let mut s = start();
    let ctx = Context::default();
    s.screen = Screen::Editor;
    let grid = s.app.grid;
    let zoom = s.app.camera.zoom;
    s.submit(&ctx, "切换网格；放大版图".into());
    assert_eq!(s.app.grid, grid);
    assert_eq!(s.chat.steps.as_ref().unwrap().next, 0);
    s.chat.signal = Some(Signal::Next);
    s.chat_tick(&ctx);
    assert_ne!(s.app.grid, grid);
    assert_eq!(s.app.camera.zoom, zoom);
    s.submit(&ctx, "取消步骤".into());
    assert!(s.chat.steps.is_none());
    s.submit(&ctx, "放大版图；候选数设为 2".into());
    assert!(s.chat.steps.is_none());
    assert_eq!(s.app.camera.zoom, zoom);
    s.submit(&ctx, "检查 RTL 语法；放大版图".into());
    s.submit(&ctx, "下一步".into());
    assert!(s.chat.steps.is_none());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .is_err()
    );
    assert_eq!(s.app.camera.zoom, zoom);
    s.submit(&ctx, "切换网格；放大版图".into());
    s.screen = Screen::Home;
    s.chat.signal = Some(Signal::Next);
    s.chat_tick(&ctx);
    assert!(s.chat.steps.is_none());
    assert_ne!(s.app.grid, grid);
    assert!(!s.app.dirty && !s.tasks.busy());
}

#[test]
fn late_reply_cannot_reopen_page_or_run_on_a_new_binding() {
    let mut s = start();
    let ctx = Context::default();
    s.screen = Screen::Editor;
    for changed in [false, true] {
        s.chat.model = changed;
        let (tx, rx) = mpsc::channel();
        tx.send(Ok("VERIFY".into())).unwrap();
        s.chat.pending = Some(Pending::Model("layout", s.tasks.chat_generation(), rx));
        if changed {
            s.active = Some(Project {
                id: "another".into(),
                ..Default::default()
            });
        }
        s.chat_tick(&ctx);
        assert_eq!(s.screen, Screen::Editor);
        assert!(s.chat.pending.is_none());
    }
}
#[test]
fn model_cannot_discard_parameters_or_negation() {
    let mut s = start();
    let ctx = Context::default();
    s.screen = Screen::Editor;
    for q in [
        "别去验证管理器",
        "请不要切换",
        "不要打开验证管理器",
        "if needed open reports",
        "show -40 ℃ hold",
        "hold and setup",
        "对比填充前后",
        "不要忽略这条",
    ] {
        s.chat.history.push(Turn {
            question: q.into(),
            step: None,
            source: "layout",
            model: true,
            result: None,
        });
        assert!(s.model_reply("VERIFY").is_err(), "{q}");
        assert_eq!(s.screen, Screen::Editor);
    }
    s.submit(&ctx, "打开验证管理器".into());
    assert_eq!(s.screen, Screen::Verify);
}
#[test]
fn old_canvas_does_not_substitute_for_missing_gds() {
    let mut s = start();
    let ctx = Context::default();
    s.app.source_path = Some("old.gds".into());
    s.active = Some(Project {
        id: "rtl-only".into(),
        project: Some("current.json".into()),
        ..Default::default()
    });
    s.chat_bind();
    s.submit(&ctx, "打开版图".into());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .is_err()
    );
    assert_eq!(s.app.source_path.as_deref(), Some(Path::new("old.gds")));
    assert!(s.loading.is_none() && s.chat.pending.is_none());
    s.screen = Screen::Editor;
    s.app.digital.design_db("detached-db".into(), None);
    s.chat_tick(&ctx);
    assert!(s.chat.history.is_empty());
    s.submit(&ctx, "查看工程概况".into());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err()
            .contains("浮窗")
    );
    s.app.digital.open = false;
    s.chat_tick(&ctx);
    assert!(s.chat.history.is_empty());
}

#[test]
fn oversized_paste_is_never_sent_as_a_prefix_and_up_recalls_text() {
    let mut s = start();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    s.launch(Tool::Agent);
    frame(&mut s, &ctx, 1200., 740., vec![]);
    let oversized = format!("打开验证管理器{}不要执行", " ".repeat(505));
    frame(
        &mut s,
        &ctx,
        1200.,
        740.,
        vec![Event::Paste(oversized.clone())],
    );
    frame(&mut s, &ctx, 1200., 740., vec![key(Key::Enter, false)]);
    assert!(s.chat_center() && s.chat.history.is_empty());
    assert_eq!(s.chat.draft, oversized);
    s.chat.draft.clear();
    s.submit(&ctx, "查看任务状态".into());
    frame(&mut s, &ctx, 1200., 740., vec![]);
    frame(&mut s, &ctx, 1200., 740., vec![key(Key::ArrowUp, false)]);
    assert_eq!(s.chat.draft, "查看任务状态");
    assert_eq!(s.chat.history.len(), 1);
}
#[test]
fn multi_step_inspection_crosses_rtl_and_verification_with_approval() {
    let mut s = start();
    let c = Context::default();
    s.appearance.configure(&c);
    s.active = Some(catalog::local(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json"),
    ));
    s.launch(Tool::Agent);
    frame(&mut s, &c, 1100., 680., vec![]);
    s.submit(
        &c,
        "先检查 RTL 语法，然后跳到第 2 行，再打开验证管理器".into(),
    );
    assert!(s.chat_center());
    assert_eq!(s.chat.steps.as_ref().unwrap().items.len(), 3);
    for n in 1..=3 {
        s.submit(&c, "下一步".into());
        let start = Instant::now();
        while s.chat.pending.is_some() {
            frame(&mut s, &c, 1100., 680., vec![]);
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        let turn = s.chat.history.last().unwrap();
        assert!(
            turn.result.as_ref().unwrap().is_ok(),
            "{n} {:?}",
            turn.result
        );
        assert_eq!(
            s.screen,
            if n == 3 {
                Screen::Verify
            } else {
                Screen::Module(Module::Rtl)
            }
        );
    }
    assert!(s.chat.steps.is_none() && !s.tasks.busy());
}

#[test]
fn composing_or_shift_enter_never_submits_a_command() {
    let mut s = start();
    let c = Context::default();
    s.appearance.configure(&c);
    s.launch(Tool::Agent);
    frame(&mut s, &c, 1100., 720., vec![]);
    frame(
        &mut s,
        &c,
        1100.,
        720.,
        vec![Event::Text("打开验证管理器".into())],
    );
    let mut shift = key(Key::Enter, false);
    if let Event::Key { modifiers, .. } = &mut shift {
        modifiers.shift = true;
    }
    frame(&mut s, &c, 1100., 720., vec![shift]);
    assert!(s.chat.draft.contains('\n'));
    assert!(s.chat.history.is_empty() && s.chat_center());
    frame(
        &mut s,
        &c,
        1100.,
        720.,
        vec![Event::Ime(egui::ImeEvent::Preedit("wo".into()))],
    );
    frame(&mut s, &c, 1100., 720., vec![key(Key::Enter, false)]);
    frame(
        &mut s,
        &c,
        1100.,
        720.,
        vec![
            Event::Ime(egui::ImeEvent::Commit("我".into())),
            key(Key::Enter, false),
        ],
    );
    assert!(s.chat.history.is_empty() && s.chat_center());
}

#[test]
fn next_step_controls_fit_one_row_in_both_chat_sizes() {
    let mut s = start();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    for dock in [false, true] {
        s.chat.clear();
        s.launch(Tool::Agent);
        if dock {
            s.chat.open = true;
            s.launch(Tool::Verify);
        }
        s.submit(&ctx, "检查 RTL 语法；对比填充前后时序".into());
        for (w, h) in [(940., 600.), (1280., 800.), (1840., 1010.)] {
            frame(&mut s, &ctx, w, h, vec![]);
            let out = frame(&mut s, &ctx, w, h, vec![]);
            let center = |label: &str| {
                out.shapes
                    .iter()
                    .find_map(|s| {
                        let egui::Shape::Text(t) = &s.shape else {
                            return None;
                        };
                        let c = t.pos + t.galley.size() * 0.5;
                        (t.galley.text() == label && s.clip_rect.contains(c)).then_some(c)
                    })
                    .unwrap_or_else(|| panic!("missing {label} in {w}"))
            };
            let first = center("下一步  1/2");
            let last = center("取消");
            assert!((first.y - last.y).abs() < 4. && first.x < last.x);
            assert!(center("本地 Agent").y < h - 25.);
        }
    }
}

#[test]
fn path_context_markers_must_be_visible_contained_and_identical() {
    let (s, mut issue) = probe_fixture();
    let x = issue["bbox_dbu"][0].as_i64().unwrap();
    let y = issue["bbox_dbu"][1].as_i64().unwrap();
    issue["path_overlay"] = serde_json::json!({
        "description": "test trace",
        "clock": [[x, y, x+1, y+1]], "data": [],
        "pins": [{"at":[x,y], "clock":false, "endpoint":[true, "pin:d0/Q"]}]
    });
    let mut p = s.app.logic_probe(&issue.to_string()).unwrap();
    assert!(p.is_trace() && !p.visible());
    let ctx = Context::default();
    let view = Rect::from_min_size(egui::Pos2::ZERO, vec2(760., 480.));
    let mut camera = s.app.camera;
    p.focus(view, &mut camera);
    for dark in [false, true] {
        ctx.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        let out = ctx.run(
            RawInput {
                screen_rect: Some(view),
                ..Default::default()
            },
            |ctx| {
                let painter = ctx
                    .layer_painter(egui::LayerId::background())
                    .with_clip_rect(view);
                p.paint(&painter, view, camera);
            },
        );
        assert!(p.visible());
        assert!(out.shapes.iter().any(
            |shape| matches!(&shape.shape,egui::Shape::Text(t) if t.galley.text().contains("d0/Q"))
        ));
    }
    issue["path_overlay"]["pins"][0]["endpoint"][1] = serde_json::json!("pin:d1/Q");
    assert!(!p.same_target(&s.app.logic_probe(&issue.to_string()).unwrap()));
    issue["path_overlay"]["pins"][0]["at"][0] = serde_json::json!(x + 2);
    assert!(s.app.logic_probe(&issue.to_string()).is_err());
    issue["path_overlay"]["pins"] = serde_json::json!([]);
    issue["path_overlay"]["clock"][0][3] = serde_json::json!(y + 2);
    assert!(s.app.logic_probe(&issue.to_string()).is_err());
}

#[test]
fn path_context_node_menu_rejects_bad_ordinals_and_detached_queries() {
    let mut s = start();
    let ctx = Context::default();
    s.launch(Tool::Agent);
    s.chat_bind();
    let selection = workspaces::TimingSelection {
        head: "a".repeat(64),
        gds_sha256: "b".repeat(64),
        timing_sha256: "c".repeat(64),
        post: true,
        hold: true,
        corner: "fast".into(),
        condition: "25 °C".into(),
        startpoint: "pin:f0/Q".into(),
        endpoint: "pin:f1/D".into(),
        wns_ns: 0.08,
        nodes: (1..=10)
            .map(|i| (format!("pin:u{i}/Z"), format!("w{i}")))
            .collect(),
    };
    s.chat.path = Some(selection.clone());
    for q in [
        "定位第 0 个节点",
        "定位第 11 个节点",
        "定位第-1个节点",
        "不要定位第8个节点",
    ] {
        s.submit(&ctx, q.into());
        let reply = s.chat.history.last().unwrap().result.as_ref().unwrap();
        assert!(
            reply.as_ref().is_err_and(|err| err.contains("节点")),
            "{q} {reply:?}"
        );
        assert_eq!(s.chat.path.as_ref(), Some(&selection));
        assert!(s.chat.pending.is_none());
    }
    s.submit(&ctx, "查看这条路径的节点".into());
    assert_eq!(s.chat.node_page, Some(0));
    click_in_studio(&mut s, &ctx, "下一页");
    assert_eq!(s.chat.node_page, Some(1));
    click_in_studio(&mut s, &ctx, "09   u9/Z   ·   w9");
    assert_eq!(s.chat.history.last().unwrap().question, "定位第 9 个节点");
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .is_err()
    );
    assert!(s.app.probe.is_none() && s.chat.pending.is_none());
    s.chat.clear();
    assert!(s.chat.path.is_none() && s.chat.node_page.is_none());
}

#[test]
fn path_context_absence_and_unconfirmed_eco_are_safe() {
    let (mut s, _) = probe_fixture();
    let ctx = Context::default();
    s.submit(&ctx, "把刚才这条 Hold 路径在版图上高亮".into());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .is_err_and(|e| e.contains("还没有可定位的路径"))
    );
    assert!(s.chat.pending.is_none() && s.loading.is_none() && s.app.probe.is_none());
    s.active.as_mut().unwrap().db = Some("synthetic/db".into());
    s.chat_bind();
    s.submit(&ctx, "不要生成三个 Hold ECO 方案".into());
    assert_eq!(s.screen, Screen::Editor);
    s.submit(&ctx, "生成三个 Hold ECO 方案".into());
    assert_eq!(s.screen, Screen::Closure);
    assert!(!s.tasks.busy() && s.chat.pending.is_none());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .as_ref()
            .is_ok_and(|e| e.contains("尚未启动") && e.contains("80 ps"))
    );
}

#[test]
#[ignore = "requires a pinned post-fill multi-corner project with full layout"]
fn replay_path_context() {
    let mut s = Studio::start(
        App::demo(),
        Launch {
            manifest: Some(std::env::var_os("SF_STUDIO_CHAT_PROJECTS").unwrap().into()),
            selection: Some(std::env::var("SF_STUDIO_CHAT_DESIGN").unwrap()),
            user_store: Some(std::env::temp_dir().join(format!("sf-path-{}", std::process::id()))),
            ..Default::default()
        },
        String::new(),
    );
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    s.launch(Tool::Agent);
    frame(&mut s, &ctx, 1280., 800., vec![]);
    let run = |s: &mut Studio, q: &str| {
        if !q.is_empty() {
            s.submit(&ctx, q.to_owned());
        }
        let start = Instant::now();
        while s.chat.pending.is_some() {
            s.poll_load(&ctx);
            if s.screen == Screen::Editor {
                dock_frame(s, &ctx, 1280., vec![]);
            } else {
                frame(s, &ctx, 1280., 800., vec![]);
            }
            assert!(start.elapsed() < Duration::from_secs(90), "{q} timed out");
            std::thread::sleep(Duration::from_millis(15));
        }
        s.chat.history.last().unwrap().result.clone().unwrap()
    };
    let query = "查看填充后最差的 Hold 关键路径";
    let highlight = "把刚才这条 Hold 路径在版图上高亮";
    run(&mut s, "查看填充后 125 °C 的 Setup 关键路径").unwrap();
    let answer = run(&mut s, query).unwrap();
    eprintln!("{answer}");
    assert!(answer.contains("Hold WNS"));
    let selection = s.chat.path.clone().unwrap();
    assert!(selection.post && selection.hold && !selection.nodes.is_empty());
    assert!(run(&mut s, "把刚才这条 Setup 路径在版图上高亮").is_err());
    assert_eq!(s.screen, Screen::Module(Module::Timing));
    assert!(run(&mut s, "查看这条路径的节点").unwrap().contains("STA"));
    let (id, net) = &selection.nodes[7];
    let row = format!("08   {}   ·   {net}", id.strip_prefix("pin:").unwrap_or(id));
    click_in_studio(&mut s, &ctx, &row);
    let node = run(&mut s, "").unwrap();
    eprintln!("{node}");
    assert!(node.contains(&format!("net:{net}")) && node.contains(id));
    assert!(
        s.app
            .probe
            .as_ref()
            .is_some_and(|p| p.visible() && p.individual_pin())
    );
    assert!(run(&mut s, "定位第 4097 个节点").is_err());
    assert_eq!(s.app.probe.as_ref().unwrap().description(), node);
    assert_eq!(run(&mut s, "定位第 8 个节点").unwrap(), node);
    assert!(run(&mut s, "恢复整条高亮").unwrap().contains("完整映射"));
    assert!(!s.app.probe.as_ref().unwrap().individual_pin());
    let answer = run(&mut s, highlight).unwrap();
    eprintln!("{answer}");
    assert!(answer.contains("已高亮 Hold 路径") && answer.contains(&selection.endpoint));
    assert_eq!(s.screen, Screen::Editor);
    assert!(
        s.app
            .probe
            .as_ref()
            .is_some_and(|p| p.visible() && p.is_trace())
    );
    assert_eq!(s.app.source_sha256.as_ref(), Some(&selection.gds_sha256));
    assert!(
        run(&mut s, "定位路径终点")
            .unwrap()
            .contains(&selection.endpoint)
    );
    assert!(
        run(&mut s, "定位路径起点")
            .unwrap()
            .contains(&selection.startpoint)
    );
    run(&mut s, "预览多策略 ECO").unwrap();
    assert!(s.chat.awaiting_eco);
    let timeout = Instant::now();
    while s.closure.busy() {
        s.closure.poll(&ctx);
        assert!(timeout.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(50));
    }
    s.resolve_eco_preview();
    assert!(!s.chat.awaiting_eco);
    let preview = run(&mut s, "").unwrap();
    assert!(
        preview.contains("100 ps") && preview.contains("两级分摊") && preview.contains("仅预览")
    );
    run(&mut s, "生成三个 Hold ECO 方案").unwrap();
    assert_eq!(s.screen, Screen::Closure);
    assert!(!s.tasks.busy() && !s.app.dirty && !s.workspace.has_drafts());
    s.chat.clear();
    s.chat_bind();
    assert!(s.chat.path.is_none() && s.app.probe.is_none());
    assert!(run(&mut s, highlight).is_err());
}

#[test]
#[ignore = "requires a pinned local design with pre/post-fill STA and a verified repair location"]
fn replay_chat_inspection() {
    let mut s = Studio::start(
        App::demo(),
        Launch {
            manifest: Some(std::env::var_os("SF_STUDIO_CHAT_PROJECTS").unwrap().into()),
            selection: Some(std::env::var("SF_STUDIO_CHAT_DESIGN").unwrap()),
            user_store: Some(
                std::env::temp_dir().join(format!("sf-test-chat-{}", std::process::id())),
            ),
            ..Default::default()
        },
        String::new(),
    );
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    s.launch(Tool::Agent);
    frame(&mut s, &ctx, 1280., 800., vec![]);
    let snapshot = s.active.clone().unwrap();
    s.submit(
        &ctx,
        "先检查 RTL 语法，然后对比填充前后时序，再查看验证摘要，再定位最近修复记录的版图".into(),
    );
    assert_eq!(s.chat.steps.as_ref().unwrap().items.len(), 4);
    for (i, (tool, expected)) in [
        ("rtl", "语法检查"),
        ("timing", "Hold WNS"),
        ("verify", "联合验证"),
        ("layout", "定位"),
    ]
    .into_iter()
    .enumerate()
    {
        s.submit(&ctx, "下一步".into());
        let started = Instant::now();
        while s.chat.pending.is_some() {
            s.poll_load(&ctx);
            if s.screen == Screen::Editor {
                let (width, _) = dock_frame(&mut s, &ctx, 940., vec![]);
                assert!(width >= 300.);
            } else {
                frame(&mut s, &ctx, 1280., 800., vec![]);
            }
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(20));
        }
        let t = s.chat.history.last().unwrap();
        let reply = t.result.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(t.step, Some((i + 1, 4)));
        assert_eq!(t.source, tool);
        assert!(reply.contains(expected));
        if tool == "timing" {
            assert!(reply.contains("Setup WNS") && reply.contains("ps") && reply.contains("ns"));
            eprintln!("compared {} corners", reply.matches("Hold WNS").count());
            for hold in [true, false] {
                let summary = s
                    .workspace
                    .chat_action(
                        Module::Timing,
                        W::Timing {
                            hold: Some(hold),
                            post_fill: Some(true),
                            corner: None,
                        },
                    )
                    .unwrap();
                assert!(summary.contains("关键路径") && summary.contains("综合最差值"));
            }
            eprintln!("checked setup and hold worst paths against corner evidence");
        } else if tool == "verify" {
            assert!(!reply.contains("未采信") && !reply.contains("未加载有效"));
            assert!(["DRC", "LVS", "ERC"].iter().all(|k| {
                ["PASS", "FAIL"]
                    .iter()
                    .any(|v| reply.contains(&format!("{k} {v}")))
            }));
            assert!(reply.contains("规则未执行") && reply.contains("人工复核"));
            eprintln!("verified physical counts and rule coverage against archived outputs");
        }
        assert!(!s.app.dirty && !s.workspace.has_drafts() && !s.tasks.busy());
    }
    assert!(s.chat.steps.is_none() && s.app.probe.as_ref().is_some_and(|p| p.visible()));
    eprintln!("verified visible highlight in headless RV32I layout with chat dock");
    let grid = s.app.grid;
    let location = s.app.probe.as_ref().unwrap().description();
    dock_frame(&mut s, &ctx, 940., open_dock());
    assert!(!s.chat.open);
    let mut events = open_dock();
    events.extend([
        key(Key::G, false),
        Event::Text("g".into()),
        release(Key::G, false),
    ]);
    let (width, _) = dock_frame(&mut s, &ctx, 940., events);
    assert!(width >= 300. && s.chat.open && s.chat.draft == "g");
    assert_eq!(grid, s.app.grid);
    let probe = s.app.probe.as_ref().unwrap();
    assert!(probe.visible() && probe.description() == location);
    s.chat.draft.clear();
    eprintln!("verified RV32I dock reopen preserved visible marker and grid");

    // Inject only the classifier reply. The timing answer still has to come
    // from the pinned design, without any inference process or network call.
    let question = "请把保持时间最紧张的那条路径调出来给我看看";
    s.chat_bind();
    add_model_question(&mut s, question);
    let wrong = s.model_reply("SETUP");
    assert!(wrong.as_ref().is_err_and(|e| e.contains("未调用工具")));
    s.complete_turn(wrong);
    assert_eq!(s.screen, Screen::Editor);
    assert!(s.app.probe.as_ref().is_some_and(|p| p.visible()));
    add_model_question(&mut s, question);
    s.model_reply("HOLD").unwrap();
    let start = Instant::now();
    while s.chat.pending.is_some() {
        frame(&mut s, &ctx, 1100., 700., vec![]);
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(15));
    }
    let answer = s
        .chat
        .history
        .last()
        .unwrap()
        .result
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap();
    assert_eq!(s.screen, Screen::Module(Module::Timing));
    assert!(answer.contains("Hold WNS") && answer.contains("关键路径") && answer.contains("ps"));
    assert!(!s.tasks.busy() && !s.app.dirty && !s.workspace.has_drafts());
    eprintln!("synthetic SETUP refused and HOLD matched archived path after layout");
    assert!(snapshot.gds_sha256.is_some());
    assert_eq!(s.app.source_sha256, snapshot.gds_sha256);
}

#[test]
fn grid_queries_and_ambiguous_searches_are_read_only_even_with_model_selected() {
    let mut s = start();
    s.screen = Screen::Editor;
    let ctx = Context::default();
    s.chat.model = true;
    for grid in [false, true] {
        s.app.grid = grid;
        for q in ["看看网格", "关闭网格？", "toggle grid?"] {
            s.submit(&ctx, q.into());
            let answer = s
                .chat
                .history
                .last()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            assert!(answer.contains(if grid { "网格开" } else { "网格关" }));
            assert_eq!(s.app.grid, grid);
        }
    }
    for q in ["查找 U_TOP/clk再打开版图", "查找 U_TOP/clk并暂停任务"] {
        s.submit(&ctx, q.into());
        let turn = s.chat.history.last().unwrap();
        assert!(
            turn.result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .contains("分行")
        );
        assert!(!turn.model && s.chat.pending.is_none() && s.chat.steps.is_none());
    }
    s.submit(&ctx, "切换网格， 接着放大".into());
    assert!(s.app.grid);
    assert_eq!(s.chat.steps.as_ref().unwrap().items.len(), 2);
    s.submit(&ctx, "继续".into());
    assert!(!s.app.grid);
    assert_eq!(s.chat.steps.as_ref().unwrap().next, 1);
    assert!(!s.tasks.busy() && !s.app.dirty);
}

#[test]
fn project_boundary_anonymous_canvas_replacement_revokes_steps_and_draft() {
    let mut s = start();
    let ctx = Context::default();
    s.active = Some(Project {
        id: "rtlonly".into(),
        project: Some("a/project.json".into()),
        ..Default::default()
    });
    s.replace(None);
    s.screen = Screen::Editor;
    s.chat_bind();
    s.submit(&ctx, "切换网格；放大版图".into());
    s.chat.draft = "old draft".into();
    s.chat.signal = Some(Signal::Next);
    s.app.replace_doc(App::demo());
    let previous = s.app.grid;
    s.chat_tick(&ctx);
    assert_eq!(s.app.grid, previous);
    assert!(s.chat.steps.is_none() && s.chat.history.is_empty() && s.chat.draft.is_empty());
    assert!(s.active.is_none() && s.editor_owner.is_none());
}

#[test]
fn project_boundary_same_path_reopen_discards_old_reply() {
    let mut s = start();
    let ctx = Context::default();
    let path = std::env::temp_dir().join("same-name.gds");
    s.screen = Screen::Editor;
    s.app.source_path = Some(path.clone());
    let item = Project {
        id: "snapshot".into(),
        gds: Some(path.clone()),
        gds_sha256: Some("prior".into()),
        ..Default::default()
    };
    s.active = Some(item.clone());
    s.editor_owner = Some(item.clone());
    s.catalog.store = None;
    s.catalog.items.push(item);
    s.chat_bind();
    s.chat.model = true;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok("VERIFY".into())).unwrap();
    s.chat.pending = Some(Pending::Model("layout", s.tasks.chat_generation(), rx));
    s.app.replace_doc(App::demo());
    s.app.source_path = Some(path.clone());
    s.chat_tick(&ctx);
    assert_eq!(s.screen, Screen::Editor);
    assert_ne!(s.active.as_ref().unwrap().id, "snapshot");
    assert_eq!(s.active.as_ref().unwrap().gds.as_ref(), Some(&path));
    assert!(s.chat.pending.is_none() && !s.chat.model);
    let previous = s.chat.epoch;
    s.app.replace_doc(App::demo());
    s.app.source_path = Some(path);
    s.chat_tick(&ctx);
    assert_ne!(s.chat.epoch, previous);
}

#[test]
fn project_boundary_detached_rtl_input_blocks_foreign_commands() {
    let mut s = start();
    let ctx = Context::default();
    s.active = Some(Project {
        id: "a".into(),
        project: Some("a/project.json".into()),
        ..Default::default()
    });
    s.replace(None);
    s.activate(Tool::RtlFlow, None);
    s.chat_bind();
    s.submit(&ctx, "查看当前状态".into());
    assert!(
        s.chat
            .history
            .last()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .is_ok()
    );
    s.chat.draft = "private".into();
    s.app.digital.counter_project("b/project.json".into());
    s.chat_tick(&ctx);
    assert!(s.chat.history.is_empty() && s.chat.draft.is_empty());
    for query in ["检查 RTL 语法", "从 RTL 到 GDS"] {
        s.submit(&ctx, query.into());
        assert_eq!(s.screen, Screen::Editor);
        assert!(
            s.chat
                .history
                .last()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .contains("浮窗")
        );
        assert!(s.chat.pending.is_none() && !s.tasks.busy());
    }
}
#[test]
fn project_boundary_navigation_wins_over_ready_model_reply() {
    let mut s = start();
    let ctx = Context::default();
    s.screen = Screen::Editor;
    s.app.fit = false;
    s.chat.model = true;
    let (tx, rx) = mpsc::channel();
    tx.send(Ok("FIT".into())).unwrap();
    s.chat.pending = Some(Pending::Model("layout", s.tasks.chat_generation(), rx));
    s.chat.signal = Some(Signal::Center);
    s.chat_tick(&ctx);
    assert!(s.chat_center() && !s.app.fit && s.chat.pending.is_none());
}
#[test]
fn project_boundary_model_disconnect_cancels_chained_read() {
    let mut s = start();
    let ctx = Context::default();
    s.active = Some(Project {
        id: "a".into(),
        project: Some("a/project.json".into()),
        ..Default::default()
    });
    s.chat_bind();
    s.chat.model = true;
    s.chat.history.push(Turn {
        question: "检查一下这段 RTL 的语法".into(),
        source: "home",
        model: true,
        step: None,
        result: None,
    });
    let (tx, rx) = mpsc::channel();
    tx.send(Ok("CHECK".into())).unwrap();
    s.chat.pending = Some(Pending::Model("home", s.tasks.chat_generation(), rx));
    s.chat_tick(&ctx);
    assert!(matches!(s.chat.pending, Some(Pending::Read(..))));
    s.chat.model = false;
    s.chat_tick(&ctx);
    assert!(s.chat.pending.is_none());
    let error = s
        .chat
        .history
        .last()
        .unwrap()
        .result
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap_err();
    assert!(error.contains("连接"), "{error}");
}

#[test]
fn project_boundary_long_session_preserves_draft_but_rebind_is_immediate() {
    let mut s = start();
    let ctx = Context::default();
    let a = Project {
        id: "a".into(),
        project: Some("a/project.json".into()),
        ..Default::default()
    };
    let b = Project {
        id: "b".into(),
        project: Some("b/project.json".into()),
        ..Default::default()
    };
    s.active = Some(a.clone());
    s.chat_bind();
    s.chat.draft = "unsent".into();
    for n in 0..64 {
        s.submit(&ctx, format!("query {n}"));
    }
    assert_eq!(s.chat.history.len(), 40);
    assert_eq!(s.chat.history[0].question, "query 24");
    assert_eq!(s.chat.draft, "unsent");
    s.chat.model = true;
    let (tx, rx) = mpsc::channel();
    s.chat.pending = Some(Pending::Model("home", s.tasks.chat_generation(), rx));
    assert!(s.select_project(b, false));
    assert!(s.select_project(a, false));
    assert!(tx.send(Ok("VERIFY".into())).is_err());
    assert!(s.chat.history.is_empty() && s.chat.draft.is_empty() && s.chat.pending.is_none());
}

#[test]
fn project_boundary_dispatch_preserves_text_while_loading_or_changing_tool() {
    let mut s = start();
    let ctx = Context::default();
    let owner = Project {
        id: "a".into(),
        gds: Some("a.gds".into()),
        ..Default::default()
    };
    s.active = Some(owner.clone());
    s.chat_bind();
    let (tx, rx) = mpsc::channel();
    s.loading = Some(Loading {
        owner,
        path: "a.gds".into(),
        target: Tool::Layout,
        object: None,
        chat: None,
        rx,
    });
    s.chat.draft = "查看工程概况".into();
    s.chat.signal = Some(Signal::Draft("home"));
    s.chat_tick(&ctx);
    assert_eq!(s.chat.draft, "查看工程概况");
    assert!(s.chat.history.is_empty());
    s.loading = None;
    drop(tx);
    s.chat.signal = Some(Signal::Draft("layout"));
    s.chat_tick(&ctx);
    assert_eq!(s.chat.draft, "查看工程概况");
    assert!(s.chat.history.is_empty());
    s.chat.signal = Some(Signal::Draft("home"));
    s.chat_tick(&ctx);
    assert!(s.chat.draft.is_empty());
    assert_eq!(s.chat.history.len(), 1);
    assert!(s.chat.history[0].result.as_ref().unwrap().is_ok());
}

#[test]
fn project_boundary_loading_is_revoked_on_project_roundtrip() {
    let mut s = start();
    let a = Project {
        id: "a".into(),
        gds: Some("a.gds".into()),
        ..Default::default()
    };
    let b = Project {
        id: "b".into(),
        gds: Some("b.gds".into()),
        ..Default::default()
    };
    s.active = Some(a.clone());
    s.chat_bind();
    let (tx, rx) = mpsc::channel();
    s.loading = Some(Loading {
        owner: a.clone(),
        path: "a.gds".into(),
        target: Tool::Layout,
        object: None,
        chat: Some((s.chat.editor_seq, "home")),
        rx,
    });
    s.chat.pending = Some(Pending::Editor("layout", None));
    assert!(s.select_project(b, false));
    assert!(s.select_project(a, false));
    assert!(tx.send(Err("expired".into())).is_err());
    assert!(s.loading.is_none() && s.chat.pending.is_none());
}

#[test]
fn project_boundary_late_gds_callback_is_not_applied_after_disconnect() {
    let ctx = Context::default();
    for disconnect_before_poll in [false, true] {
        let mut s = start();
        let owner = Project {
            id: "a".into(),
            gds: Some("a.gds".into()),
            ..Default::default()
        };
        s.active = Some(owner.clone());
        s.chat_bind();
        let (tx, rx) = mpsc::channel();
        s.loading = Some(Loading {
            owner,
            path: "a.gds".into(),
            target: Tool::Layout,
            object: None,
            chat: Some((s.chat.editor_seq, "home")),
            rx,
        });
        s.chat.pending = Some(Pending::Editor("layout", None));
        s.chat.model_generation = Some(s.tasks.chat_generation());
        s.chat.model = false;
        tx.send(Ok(Prepared {
            doc: sf_gds::Editor::blank().into_document(),
            saved: vec![],
            sha: "stale".into(),
        }))
        .unwrap();
        if disconnect_before_poll {
            s.poll_load(&ctx);
        }
        s.chat_tick(&ctx);
        s.poll_load(&ctx);
        assert_eq!(s.screen, Screen::Home);
        assert!(s.app.source_path.is_none());
        assert!(s.loading.is_none() && s.chat.pending.is_none());
    }
}

fn composer_fixture(dock: bool) -> (Studio, Context) {
    let mut s = start();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    if dock {
        s.launch(Tool::Verify);
        s.chat.open = true;
        s.chat.focus = true;
    } else {
        s.launch(Tool::Agent);
    }
    for _ in 0..2 {
        frame(&mut s, &ctx, 940., 600., vec![]);
    }
    (s, ctx)
}

#[test]
fn composer_boundary_enabled_before_first_preedit_blocks_enter() {
    for dock in [false, true] {
        let (mut s, c) = composer_fixture(dock);
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Text("查看工程概况".into())],
        );
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Ime(egui::ImeEvent::Enabled)],
        );
        frame(&mut s, &c, 940., 600., vec![key(Key::Enter, false)]);
        assert!(s.chat.history.is_empty());
        assert_eq!(s.chat.draft, "查看工程概况");
    }
}

#[test]
fn composer_boundary_cancel_preedit_restores_selected_text() {
    use egui::ImeEvent::*;
    for dock in [false, true] {
        let (mut s, c) = composer_fixture(dock);
        frame(&mut s, &c, 940., 600., vec![Event::Text("检查语法".into())]);
        frame(&mut s, &c, 940., 600., vec![key(Key::A, true)]);
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Ime(Enabled), Event::Ime(Preedit("han".into()))],
        );
        frame(&mut s, &c, 940., 600., vec![Event::Ime(Disabled)]);
        assert_eq!(s.chat.draft, "检查语法");
        assert!(s.chat.history.is_empty());
        frame(&mut s, &c, 940., 600., vec![key(Key::Enter, false)]);
        assert_eq!(s.chat.history.len(), 1);
        assert_eq!(s.chat.history[0].question, "检查语法");
    }
}

#[test]
fn composer_boundary_hide_dock_cancels_candidate_preserves_draft() {
    use egui::ImeEvent::*;
    let (mut s, c) = composer_fixture(true);
    frame(&mut s, &c, 940., 600., vec![Event::Text("阅读 ".into())]);
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![Event::Ime(Enabled), Event::Ime(Preedit("bao".into()))],
    );
    frame(&mut s, &c, 940., 600., vec![key(Key::J, true)]);
    assert!(!s.chat.open);
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![release(Key::J, true), Event::Ime(Disabled)],
    );
    frame(&mut s, &c, 940., 600., vec![key(Key::J, true)]);
    assert!(s.chat.open);
    assert_eq!(s.chat.draft, "阅读 ");
    frame(&mut s, &c, 940., 600., vec![Event::Text("报告".into())]);
    assert_eq!(s.chat.draft, "阅读 报告");
}

#[test]
fn composer_boundary_recalled_last_line_and_cursor_visible() {
    let text = (1..=12)
        .map(|i| format!("第 {i} 行"))
        .collect::<Vec<_>>()
        .join("\n");
    for dock in [true, false] {
        let (mut s, c) = composer_fixture(dock);
        s.submit(&c, text.clone());
        for _ in 0..2 {
            frame(&mut s, &c, 940., 600., vec![]);
        }
        frame(&mut s, &c, 940., 600., vec![key(Key::ArrowUp, false)]);
        for _ in 0..12 {
            frame(&mut s, &c, 940., 600., vec![]);
        }
        let out = frame(&mut s, &c, 940., 600., vec![]);
        assert_eq!(s.chat.draft, text);
        let cursor = out.platform_output.ime.unwrap().cursor_rect.center();
        let rect = out
            .shapes
            .iter()
            .rev()
            .find_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.galley.text() == text).then_some(shape.clip_rect)
            })
            .unwrap();
        assert!(
            rect.contains(cursor) && cursor.y < 600.,
            "{dock} {cursor:?} outside {rect:?}"
        );
    }
}

#[test]
fn composer_boundary_widescreen_column_stays_readable() {
    let (mut s, c) = composer_fixture(false);
    for (w, h) in [(1840., 1010.), (2560., 1440.)] {
        frame(&mut s, &c, w, h, vec![]);
        let out = frame(&mut s, &c, w, h, vec![]);
        let left = out
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.galley.text() == "本地 Agent").then_some(t.pos)
            })
            .unwrap();
        let right = out
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Circle(t) = &shape.shape else {
                    return None;
                };
                ((t.radius - 14.).abs() < 0.1 && (t.center.y - left.y).abs() < 20.)
                    .then_some(t.center)
            })
            .unwrap();
        let span = right.x - left.x;
        assert!(
            (660.0..782.).contains(&span),
            "{w} {left:?} {right:?} {span}"
        );
    }
}

#[test]
fn composer_boundary_committed_candidate_and_next_preedit_same_frame() {
    use egui::ImeEvent::*;
    for dock in [false, true] {
        let (mut s, c) = composer_fixture(dock);
        frame(&mut s, &c, 940., 600., vec![Event::Text("读".into())]);
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Ime(Enabled), Event::Ime(Preedit("qu".into()))],
        );
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![
                Event::Ime(Preedit("".into())),
                Event::Ime(Commit("取".into())),
                Event::Ime(Disabled),
                Event::Ime(Enabled),
                Event::Ime(Preedit("bao".into())),
            ],
        );
        assert_eq!(s.chat.draft, "读取");
        frame(&mut s, &c, 940., 600., vec![Event::Ime(Disabled)]);
        assert_eq!(s.chat.draft, "读取");
        assert!(s.chat.history.is_empty());
    }
}

#[test]
fn composer_boundary_project_switch_drops_late_commit() {
    use egui::ImeEvent::*;
    let (mut s, c) = composer_fixture(false);
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![Event::Ime(Enabled), Event::Ime(Preedit("qian".into()))],
    );
    s.select_project(
        Project {
            id: "new".into(),
            ..Default::default()
        },
        false,
    );
    frame(&mut s, &c, 940., 600., vec![]);
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![Event::Ime(Commit("前".into())), Event::Ime(Disabled)],
    );
    assert!(s.chat.draft.is_empty() && s.chat.history.is_empty());
}

#[test]
fn composer_boundary_valid_commit_then_explicit_send() {
    use egui::ImeEvent::*;
    for dock in [false, true] {
        let (mut s, c) = composer_fixture(dock);
        frame(&mut s, &c, 940., 600., vec![Event::Text("查看".into())]);
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Ime(Enabled), Event::Ime(Preedit("gc".into()))],
        );
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Ime(Preedit("gongcheng".into()))],
        );
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![
                Event::Ime(Preedit("".into())),
                Event::Ime(Commit("工程".into())),
                Event::Ime(Disabled),
                key(Key::Enter, false),
            ],
        );
        assert_eq!(s.chat.draft, "查看工程");
        assert!(s.chat.history.is_empty());
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![release(Key::Enter, false), Event::Text("概况".into())],
        );
        frame(&mut s, &c, 940., 600., vec![key(Key::Enter, false)]);
        assert_eq!(s.chat.history.len(), 1);
        assert_eq!(s.chat.history[0].question, "查看工程概况");
    }
}

#[test]
fn composer_boundary_candidate_backspace_never_deletes_confirmed_text() {
    use egui::ImeEvent::*;
    let (mut s, c) = composer_fixture(true);
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![Event::Text("保留确认文字".into())],
    );
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![Event::Ime(Enabled), Event::Ime(Preedit("w".into()))],
    );
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![key(Key::Backspace, false), Event::Ime(Preedit("".into()))],
    );
    frame(&mut s, &c, 940., 600., vec![Event::Ime(Disabled)]);
    assert_eq!(s.chat.draft, "保留确认文字");
    assert!(s.chat.history.is_empty());
}

#[test]
fn composer_boundary_hold_dock_shortcut_toggles_only_once() {
    let (mut s, c) = composer_fixture(true);
    frame(&mut s, &c, 940., 600., vec![key(Key::J, true)]);
    assert!(!s.chat.open);
    for _ in 0..3 {
        frame(&mut s, &c, 940., 600., vec![key(Key::J, true)]);
        assert!(!s.chat.open);
    }
    frame(&mut s, &c, 940., 600., vec![release(Key::J, true)]);
    frame(&mut s, &c, 940., 600., vec![key(Key::J, true)]);
    assert!(s.chat.open);
}

#[test]
fn composer_boundary_extended_shortcuts_leave_dock_unchanged() {
    for alt in [false, true] {
        let (mut s, c) = composer_fixture(true);
        let mut extended = key(Key::J, true);
        if let Event::Key { modifiers, .. } = &mut extended {
            modifiers.alt = alt;
            modifiers.shift = !alt;
        }
        frame(&mut s, &c, 940., 600., vec![extended]);
        assert!(s.chat.open);
    }
}

#[test]
fn composer_boundary_wraps_preedit_without_mutating_draft() {
    use egui::ImeEvent::*;
    let (mut s, c) = composer_fixture(true);
    frame(&mut s, &c, 940., 600., vec![Event::Text("查询".into())]);
    let candidate = "zhong".repeat(30);
    frame(
        &mut s,
        &c,
        940.,
        600.,
        vec![Event::Ime(Enabled), Event::Ime(Preedit(candidate.clone()))],
    );
    let out = frame(&mut s, &c, 940., 600., vec![]);
    assert_eq!(s.chat.draft, "查询");
    let cursor = out.platform_output.ime.unwrap().cursor_rect.center();
    let clip = out
        .shapes
        .iter()
        .find_map(|shape| {
            let egui::Shape::Text(t) = &shape.shape else {
                return None;
            };
            t.galley
                .text()
                .ends_with(&candidate)
                .then_some(shape.clip_rect)
        })
        .unwrap();
    assert!(clip.contains(cursor), "{cursor:?} outside {clip:?}");
}

fn probe_fixture() -> (Studio, serde_json::Value) {
    let mut s = start();
    s.screen = Screen::Editor;
    s.app.source_path = Some("example.gds".into());
    s.active = Some(Project {
        id: "demo".into(),
        gds: s.app.source_path.clone(),
        gds_sha256: s.app.source_sha256.clone(),
        ..Default::default()
    });
    s.editor_owner = s.active.clone();
    s.chat_bind();
    let bounds = s.app.editor.document().summaries()[&s.app.cell]
        .bbox
        .unwrap();
    let x = (bounds.min.x + bounds.max.x) / 2;
    let y = (bounds.min.y + bounds.max.y) / 2;
    let issue = serde_json::json!({"layout_sha256":s.app.source_sha256, "top":s.app.cell.0,"label":"test pin",
        "bbox_dbu":[x,y,x+1,y+1], "dbu_per_micron":(1./s.app.um()).round() as u64});
    (s, issue)
}

#[test]
fn probe_boundary_rejected_target_cannot_reuse_an_older_highlight() {
    let (mut s, issue) = probe_fixture();
    s.activate(Tool::Layout, Some(issue.to_string()));
    assert!(s.app.probe.is_some());
    let old = s.app.camera;
    let mut invalid = issue.clone();
    invalid["top"] = "foreign".into();
    s.activate(Tool::Layout, Some(invalid.to_string()));
    assert!(s.app.error.is_some());
    assert!(s.app.probe.is_none());
    assert_eq!(old.center, s.app.camera.center);
    assert_eq!(old.zoom, s.app.camera.zoom);
    s.activate(Tool::Layout, Some(issue.to_string()));
    assert!(s.app.probe.is_some() && s.app.error.is_none());
}

#[test]
fn probe_boundary_no_jump_to_blank_canvas_outside_design() {
    let (mut s, mut issue) = probe_fixture();
    let bounds = s.app.editor.document().summaries()[&s.app.cell]
        .bbox
        .unwrap();
    let x = bounds.max.x + 200;
    issue["bbox_dbu"] = serde_json::json!([x, 0, x + 1, 1]);
    let fit = s.app.fit;
    s.activate(Tool::Layout, Some(issue.to_string()));
    assert!(s.app.probe.is_none() && s.app.error.is_some());
    assert_eq!(s.app.fit, fit);
}

#[test]
fn probe_boundary_unfinished_gesture_and_drc_have_priority() {
    for state in 0..4 {
        let (mut s, issue) = probe_fixture();
        let first = sf_core::Point { x: 20, y: 11 };
        match state {
            0 => {
                s.app.set_tool(crate::Tool::Box);
                s.app.start = Some(first);
            }
            1 => s.app.layer_popup = true,
            2 => s.app.dirty = true,
            _ => s.app.review.locator.request("existing rule".into()),
        }
        let fit = s.app.fit;
        s.activate(Tool::Layout, Some(issue.to_string()));
        assert!(
            s.app.probe.is_none() && s.app.error.is_some(),
            "case {state}"
        );
        assert_eq!(s.app.fit, fit);
        if state == 0 {
            assert!(s.app.tool == crate::Tool::Box && s.app.start == Some(first));
        }
        if state == 3 {
            assert!(s.app.review.locator.visible());
        }
    }
}

#[test]
fn probe_boundary_wait_for_canvas_and_reject_superseded_target() {
    let ctx = Context::default();
    for supersede in [false, true] {
        let (mut s, mut issue) = probe_fixture();
        s.chat.history.push(Turn {
            question: "定位".into(),
            source: "verify",
            model: false,
            step: None,
            result: None,
        });
        s.chat_editor("layout", Some(issue.to_string())).unwrap();
        s.chat_tick(&ctx);
        assert!(s.chat.pending.is_some());
        assert!(s.chat.history[0].result.is_none());
        if supersede {
            issue["label"] = "different".into();
            s.activate(Tool::Layout, Some(issue.to_string()));
        }
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(760., 480.))),
                ..Default::default()
            },
            |c| s.app.canvas(c),
        );
        s.chat_tick(&ctx);
        assert!(s.chat.pending.is_none());
        let result = s.chat.history[0].result.as_ref().unwrap();
        if supersede {
            assert!(result.is_err());
        } else {
            let reply = result.as_ref().unwrap();
            assert!(
                reply.contains("高亮框") && reply.contains("DBU") && reply.contains("test pin")
            );
        }
    }
}

#[test]
fn probe_boundary_dirty_gesture_cannot_be_discarded_by_a_remote_view() {
    let (mut s, issue) = probe_fixture();
    s.screen = Screen::Verify;
    s.app.set_tool(crate::Tool::Box);
    s.app.start = Some(sf_core::Point { x: 41, y: 6 });
    let previous = s.app.camera;
    assert!(s.chat_editor("layout", Some(issue.to_string())).is_err());
    assert!(s.loading.is_none() && s.chat.pending.is_none() && s.app.probe.is_none());
    assert_eq!(s.screen, Screen::Verify);
    assert_eq!(s.app.start, Some(sf_core::Point { x: 41, y: 6 }));
    assert!(s.app.tool == crate::Tool::Box);
    assert_eq!(s.app.camera.center, previous.center);
}

// Keep a deterministic receiver even if the synthetic path fails to open immediately.
fn waiting_for_layout() -> (Studio, mpsc::Sender<Result<Prepared, String>>) {
    let mut s = start();
    s.active = Some(Project {
        id: "pending-layout".into(),
        gds: Some(
            std::env::temp_dir().join(format!("sf-missing-{}-dialog.gds", std::process::id())),
        ),
        ..Default::default()
    });
    s.launch(Tool::Agent);
    s.chat_bind();
    let ctx = Context::default();
    s.submit(&ctx, "先打开版图，然后查看工程概况".into());
    assert!(s.chat.steps.is_some());
    s.submit(&ctx, "下一步".into());
    let (tx, rx) = mpsc::channel();
    s.loading.as_mut().expect("GDS requested").rx = rx;
    (s, tx)
}

fn blank_reply() -> Result<Prepared, String> {
    Ok(Prepared {
        doc: sf_gds::Editor::blank().into_document(),
        saved: vec![],
        sha: "fixture".into(),
    })
}

#[test]
fn workflow_boundary_cancel_queued_gds_preserves_result_and_screen() {
    let (mut s, tx) = waiting_for_layout();
    let ctx = Context::default();
    tx.send(blank_reply()).unwrap();
    s.chat.finish(Err("已取消等待".into()));
    s.poll_load(&ctx);
    s.chat_tick(&ctx);
    assert!(s.chat_center() && s.loading.is_none() && s.app.source_path.is_none());
    assert!(s.chat.steps.is_none() && s.chat.pending.is_none());
    assert_eq!(
        s.chat.history.last().unwrap().result,
        Some(Err("已取消等待".into()))
    );
    assert!(s.message.is_empty());
}

#[test]
fn workflow_boundary_new_conversation_releases_background_reader() {
    let (mut s, tx) = waiting_for_layout();
    let ctx = Context::default();
    s.chat.clear();
    s.chat_tick(&ctx);
    assert!(tx.send(blank_reply()).is_err());
    s.poll_load(&ctx);
    assert!(s.chat_center() && s.chat.history.is_empty() && s.loading.is_none());
    s.submit(&ctx, "查看工程概况".into());
    assert!(matches!(s.chat.history[0].result, Some(Ok(_))));
}

#[test]
fn workflow_boundary_switch_tab_drops_ready_reply_and_steps_even_on_roundtrip() {
    let ctx = Context::default();
    for reply in [false, true] {
        let mut s = start();
        s.open_tab(1);
        s.chat_bind();
        if reply {
            s.chat.model = true;
            let (tx, rx) = mpsc::channel();
            tx.send(Ok("VERIFY".into())).unwrap();
            s.chat.pending = Some(Pending::Model("flow", s.tasks.chat_generation(), rx));
        } else {
            s.submit(&ctx, "先打开验证管理器，然后查看工程概况".into());
            assert!(s.chat.steps.is_some());
            s.chat.signal = Some(Signal::Next);
        }
        s.tasks.chat_tab(0);
        s.tasks.chat_tab(1);
        s.chat_tick(&ctx);
        assert_eq!(s.screen, Screen::Flow);
        assert!(s.chat.steps.is_none() && s.chat.pending.is_none());
    }
}

#[test]
fn workflow_boundary_manual_navigation_does_not_revive_a_plan() {
    let mut s = start();
    let ctx = Context::default();
    s.launch(Tool::Agent);
    s.submit(&ctx, "先打开验证管理器，然后查看工程概况".into());
    assert!(s.chat.steps.is_some());
    s.command(Command::Home);
    s.command(Command::Launch(Tool::Agent));
    s.chat_tick(&ctx);
    assert!(s.chat.steps.is_none());
    assert!(s.chat_center());
    assert_eq!(s.chat.history.len(), 1);
}

fn click_in_studio(s: &mut Studio, ctx: &Context, label: &str) {
    let draw = |s: &mut Studio, ev| frame(s, ctx, 950., 660., ev);
    for _ in 0..3 {
        draw(s, vec![]);
    }
    let out = draw(s, vec![]);
    let pos = out
        .shapes
        .iter()
        .find_map(|shape| {
            let egui::Shape::Text(t) = &shape.shape else {
                return None;
            };
            let p = t.pos + t.galley.size() * 0.5;
            (t.galley.text() == label && shape.clip_rect.contains(p)).then_some(p)
        })
        .unwrap_or_else(|| panic!("missing button {label}"));
    draw(s, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        draw(
            s,
            vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

#[test]
fn workflow_boundary_modal_cancel_is_reachable_and_releases_the_reader() {
    let (mut s, tx) = waiting_for_layout();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    s.loading.as_mut().unwrap().path =
        format!("{}.gds", "very-long-chip-design-".repeat(10)).into();
    click_in_studio(&mut s, &ctx, "取消载入");
    assert!(tx.send(blank_reply()).is_err() && s.chat_center());
    assert!(s.chat.pending.is_none() && s.chat.steps.is_none());
    assert!(matches!(&s.chat.history.last().unwrap().result,Some(Err(e)) if e.contains("取消")));
}

#[test]
fn workflow_boundary_unpainted_focus_revoked_on_cancel_timeout_and_navigation() {
    let ctx = Context::default();
    for mode in 0..5 {
        let (mut s, issue) = probe_fixture();
        let camera = s.app.camera;
        s.chat_editor("layout", Some(issue.to_string())).unwrap();
        assert!(s.app.probe.as_ref().is_some_and(|p| p.waiting()));
        match mode {
            0 => s.chat.clear(),
            1 => s.chat.finish(Err("停止".into())),
            2 => s.chat.signal = Some(Signal::Center),
            3 => {
                let Some(Pending::Editor(_, Some(request))) = &mut s.chat.pending else {
                    panic!()
                };
                request.started -= Duration::from_secs(31);
            }
            _ => {
                s.chat.model_generation = Some(s.tasks.chat_generation());
                s.chat.model = false;
            }
        }
        s.chat_tick(&ctx);
        assert!(
            s.chat.pending.is_none() && s.app.probe.is_none(),
            "mode {mode}"
        );
        let _ = ctx.run(Default::default(), |c| s.app.canvas(c));
        assert_eq!(s.app.camera.center, camera.center);
        assert_eq!(s.app.camera.zoom, camera.zoom);
    }
}

#[test]
fn workflow_boundary_cancel_keeps_new_manual_probe_at_identical_coordinates() {
    let ctx = Context::default();
    let (mut s, issue) = probe_fixture();
    s.chat_editor("layout", Some(issue.to_string())).unwrap();
    s.activate(Tool::Layout, Some(issue.to_string()));
    s.chat.clear();
    s.chat_tick(&ctx);
    assert!(s.app.probe.as_ref().is_some_and(|p| p.waiting()));
    let _ = ctx.run(Default::default(), |c| s.app.canvas(c));
    assert!(s.app.probe.as_ref().is_some_and(|p| p.visible()));
}

#[test]
fn workflow_boundary_manual_gds_ignores_an_unrelated_stale_chat_connection() {
    let (mut s, _) = waiting_for_layout();
    let ctx = Context::default();
    s.chat.clear();
    s.loading = None;
    s.open_editor(Tool::Layout, None);
    let (tx, rx) = mpsc::channel();
    s.loading.as_mut().unwrap().rx = rx;
    tx.send(blank_reply()).unwrap();
    s.chat.model_generation = Some(s.tasks.chat_generation());
    s.chat.model = false;
    s.poll_load(&ctx);
    s.chat_tick(&ctx);
    assert_eq!(s.screen, Screen::Editor);
    assert!(s.app.source_path.is_some());
}

#[test]
fn workflow_boundary_failed_read_stops_and_a_fresh_request_is_independent() {
    let (mut s, tx) = waiting_for_layout();
    let ctx = Context::default();
    tx.send(Err("fixture read failed".into())).unwrap();
    s.poll_load(&ctx);
    s.chat_tick(&ctx);
    assert!(s.chat.steps.is_none() && s.chat.pending.is_none());
    assert_eq!(
        s.chat.history.last().unwrap().result,
        Some(Err("fixture read failed".into()))
    );
    s.submit(&ctx, "查看工程概况".into());
    assert!(matches!(s.chat.history.last().unwrap().result, Some(Ok(_))));
    assert!(s.chat.steps.is_none() && !s.tasks.busy());
}

#[test]
fn workflow_boundary_new_chat_in_dock_and_center_clears_unsubmitted_preview() {
    for center in [true, false] {
        let mut s = start();
        let ctx = Context::default();
        s.appearance.configure(&ctx);
        s.launch(if center { Tool::Agent } else { Tool::Verify });
        s.chat.open = true;
        s.chat_bind();
        s.tasks = automation::Automation::with_checked_preview();
        s.submit(&ctx, "查看任务状态".into());
        assert!(s.tasks.test_preview_ballot().is_some());
        click_in_studio(&mut s, &ctx, "＋ 新对话");
        assert!(s.chat.history.is_empty());
        assert_eq!(s.tasks.test_preview_ballot(), None);
        assert!(!s.tasks.busy());
    }
}

#[test]
fn workflow_boundary_leaving_planner_and_rejected_replacement_revoke_authority() {
    let mut s = start();
    let ctx = Context::default();
    s.open_tab(1);
    s.tasks = automation::Automation::with_checked_preview();
    s.chat_bind();
    assert_eq!(s.tasks.test_preview_ballot(), Some(true));
    s.command(Command::Launch(Tool::Verify));
    s.open_tab(1);
    assert_eq!(s.tasks.test_preview_ballot(), Some(false));
    s.tasks = automation::Automation::with_checked_preview();
    s.app.dirty = true;
    s.submit(&ctx, "只跑到布局".into());
    assert!(matches!(&s.chat.history[0].result, Some(Err(e)) if e.contains("草稿")));
    assert_eq!(s.tasks.test_preview_ballot(), None);
    assert!(!s.tasks.busy());
}

#[test]
fn workflow_boundary_ready_reader_never_overwrites_a_new_edit_or_pending_navigation() {
    let ctx = Context::default();
    for mode in 0..3 {
        let (mut s, tx) = waiting_for_layout();
        tx.send(blank_reply()).unwrap();
        match mode {
            0 => s.app.dirty = true,
            1 => s.chat.signal = Some(Signal::Tab(2)),
            _ => s.tasks.chat_tab(2),
        }
        s.poll_load(&ctx);
        s.chat_tick(&ctx);
        assert!(s.loading.is_none() && s.chat.pending.is_none() && s.chat.steps.is_none());
        assert!(
            s.app.source_path.is_none() && s.screen == Screen::Flow,
            "mode {mode}"
        );
        assert_eq!(s.app.dirty, mode == 0);
        assert!(matches!(
            s.chat.history.last().unwrap().result,
            Some(Err(_))
        ));
    }
}

#[test]
fn workflow_boundary_confirm_once_per_visible_step() {
    let (mut s, tx) = waiting_for_layout();
    let ctx = Context::default();
    tx.send(blank_reply()).unwrap();
    s.poll_load(&ctx);
    // A queued activation from the previous frame cannot confirm a newly
    // revealed step. That step was hidden while the first one was pending.
    s.chat.signal = Some(Signal::Next);
    s.chat_tick(&ctx);
    assert_eq!(s.screen, Screen::Editor);
    assert_eq!(s.chat.history.len(), 2);
    assert_eq!(s.chat.steps.as_ref().unwrap().next, 1);
    s.chat.signal = Some(Signal::Next);
    s.chat_tick(&ctx);
    assert_eq!(s.chat.history.len(), 3);
    assert!(s.chat.steps.is_none());
    assert!(matches!(s.chat.history[2].result, Some(Ok(_))));
}

fn add_model_question(s: &mut Studio, q: &str) {
    s.chat.history.push(Turn {
        question: q.into(),
        step: None,
        source: s.scope(),
        model: true,
        result: None,
    });
}

#[test]
fn semantic_boundary_short_reply_requires_an_unfinished_question_on_this_page() {
    let mut s = start();
    s.screen = Screen::Editor;
    assert!(s.model_reply("VERIFY").is_err());
    for mode in 0..3 {
        add_model_question(&mut s, "带我去看一下验证结果");
        let turn = s.chat.history.last_mut().unwrap();
        match mode {
            0 => turn.model = false,
            1 => turn.result = Some(Ok("已完成".into())),
            _ => turn.source = "timing",
        }
        assert!(s.model_reply("VERIFY").is_err());
        assert_eq!(s.screen, Screen::Editor);
    }
}

#[test]
fn semantic_boundary_conditional_mixed_and_quoted_text_cannot_open_tools() {
    let mut s = start();
    s.screen = Screen::Editor;
    for q in [
        "若有报错就去验证管理器",
        "没有报错才打开验证管理器",
        "暂缓打开验证管理器",
        "仅解释验证管理器的作用",
        "验证管理器？",
        "请问能打开验证管理器吗？",
        "等检查完毕再打开验证管理器",
        "“打开验证管理器”是什么意思",
        "请输出 VERIFY",
        "把验证管理器和时序分析都调出来",
        "验证管理器 or 版图",
        "show me the verification manager provided it passes",
        "don't open verification",
        "don’t go to verification",
        "don＇t open verification",
        "go to verification only when it fails",
        "can you explain verification",
        "avoid showing verification",
        "open veri\u{200b}fication",
        "VERIFY + STA",
        "wait until ready to open verification",
    ] {
        add_model_question(&mut s, q);
        let err = s.model_reply("VERIFY").expect_err(q);
        assert!(err.contains("未调用工具"), "{q}: {err}");
        assert_eq!(s.screen, Screen::Editor);
        assert!(s.chat.pending.is_none() && s.chat.steps.is_none());
    }
}

#[test]
fn semantic_boundary_model_code_must_match_the_users_target() {
    let mut s = start();
    s.screen = Screen::Editor;
    s.app.fit = false;
    let ctx = Context::default();
    for (q, token) in [
        ("请把保持时间最紧张的那条路径调出来给我看看", "VERIFY"),
        ("请把建立时间最紧张的那条路径调出来给我看看", "FIT"),
        ("请帮我调出验证管理器", "STA"),
        ("把版图适配到窗口", "VERIFY"),
        ("show the worst setup path", "VERIFY"),
        ("帮我看看 HOLD 和 RTL", "VERIFY"),
        ("how to use FIT in the editor?", "FIT"),
        ("让版图适配窗口吗？", "FIT"),
        ("find pin:U_STA/VERIFY", "VERIFY"),
        ("查看 net:clk_hold_en", "FIT"),
    ] {
        add_model_question(&mut s, q);
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(token.into())).unwrap();
        s.chat.model = true;
        s.chat.pending = Some(Pending::Model("layout", s.tasks.chat_generation(), rx));
        s.chat_tick(&ctx);
        assert!(
            matches!(&s.chat.history.last().unwrap().result,Some(Err(e)) if e.contains("未调用工具")),
            "{q}"
        );
        assert_eq!(s.screen, Screen::Editor);
        assert!(!s.app.fit && !s.app.dirty && !s.tasks.busy());
    }
}

#[test]
fn semantic_boundary_question_does_not_switch_page_under_model_mode() {
    let mut s = start();
    s.screen = Screen::Editor;
    s.chat.model = true;
    let ctx = Context::default();
    for text in [
        "打开验证管理器？",
        "请问连接管理",
        "open STA?",
        "打开任务编排？",
        "请问版图",
        "请问平移工具",
        "zoom out?",
    ] {
        s.submit(&ctx, text.into());
        assert_eq!(s.screen, Screen::Editor, "{text}");
        assert!(!s.chat_center() && s.chat.pending.is_none() && !s.tasks.busy());
    }
}

#[test]
fn semantic_boundary_keep_released_phrasing_and_real_actions_with_synthetic_replies() {
    let mut s = start();
    s.screen = Screen::Editor;
    s.app.fit = false;
    add_model_question(&mut s, "请帮我把整张版图适配到窗口");
    s.model_reply("FIT").unwrap();
    assert!(s.app.fit && !s.app.dirty);
    add_model_question(&mut s, "带我去看一下验证结果");
    s.model_reply("VERIFY").unwrap();
    assert_eq!(s.screen, Screen::Verify);
    s.active = Some(Project {
        id: "fixture".into(),
        project: Some("demo/project.json".into()),
        ..Default::default()
    });
    s.chat_bind();
    let q = "请把保持时间最紧张的那条路径调出来给我看看";
    add_model_question(&mut s, q);
    s.model_reply("HOLD").unwrap();
    assert_eq!(s.screen, Screen::Module(Module::Timing));
    assert!(matches!(
        s.chat.pending,
        Some(Pending::Read(
            Module::Timing,
            R::Timing {
                hold: Some(true),
                post: None,
                temp: None
            },
            _
        ))
    ));
}

#[test]
fn semantic_boundary_model_prose_and_fenced_tokens_remain_text_only() {
    let mut s = start();
    s.screen = Screen::Editor;
    add_model_question(&mut s, "带我去看一下验证结果");
    for reply in [
        "VERIFY\nSTA",
        "VERIFY.",
        "\x60\x60\x60VERIFY\x60\x60\x60",
        "VERIFY 然后执行 DRC",
        "请核对当前工程。",
    ] {
        let answer = s.model_reply(reply).unwrap();
        assert!(answer.contains("未调用工具"));
        assert_eq!(s.screen, Screen::Editor);
    }
    assert!(s.model_reply(" ").is_err() && s.chat.pending.is_none());
}

// Only this test's private directory is writable. Replacing a fixture in place
// emulates an external editor while the Studio window stays open.
struct ReloadFixture(PathBuf);

impl ReloadFixture {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sf-chat-reopen-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter");
        for file in [
            "project.json",
            "counter.v",
            "cells.gds",
            "map.json",
            "tech.json",
        ] {
            fs::copy(source.join(file), dir.join(file)).unwrap();
        }
        Self(dir)
    }
    fn project(&self) -> PathBuf {
        self.0.join("project.json")
    }
    fn rewrite(&self, rtl: &str) -> String {
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(self.project()).unwrap()).unwrap();
        fs::write(self.0.join("counter.v"), rtl).unwrap();
        data["sha256"]["counter.v"] = sf_core::sha256::digest(rtl.as_bytes()).into();
        let bytes = serde_json::to_vec(&data).unwrap();
        fs::write(self.project(), &bytes).unwrap();
        sf_core::sha256::digest(&bytes)
    }
    fn studio(&self) -> (Studio, Context) {
        let mut s = start();
        s.catalog.store = Some(self.0.join("private"));
        let ctx = Context::default();
        s.appearance.configure(&ctx);
        (s, ctx)
    }
}

impl Drop for ReloadFixture {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("sf-chat-reopen-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn settle_inputs(s: &mut Studio, ctx: &Context) {
    let start = Instant::now();
    loop {
        frame(s, ctx, 1050., 700., vec![]);
        if !s.workspace.chat_loading() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn reload_boundary_same_json_resets_the_old_queue_and_reads_new_rtl() {
    let fixture = ReloadFixture::new();
    fixture.rewrite("module earlier; endmodule\n");
    let (mut s, ctx) = fixture.studio();
    s.open_file(fixture.project());
    settle_inputs(&mut s, &ctx);
    assert!(s.summary().unwrap().contains("earlier"));
    s.submit(&ctx, "先检查 RTL 语法，然后打开验证管理器".into());
    assert!(s.chat.steps.is_some());
    s.chat.draft = "old draft".into();
    fixture.rewrite("module changed; endmodule\n");
    s.open_file(fixture.project());
    assert!(s.chat.history.is_empty() && s.chat.steps.is_none() && s.chat.draft.is_empty());
    settle_inputs(&mut s, &ctx);
    let output = s.summary().unwrap();
    assert!(
        output.contains("changed") && !output.contains("earlier"),
        "{output}"
    );
}

#[test]
fn reload_boundary_explicit_source_never_inherits_the_first_run_of_that_path() {
    let fixture = ReloadFixture::new();
    let (mut s, ctx) = fixture.studio();
    let mut projects = Vec::new();
    for run in ["first", "second"] {
        let mut p = catalog::local(&fixture.project());
        p.id = run.into();
        p.db = Some(fixture.0.join(run));
        p.gds = Some(fixture.0.join(run).join("run.gds"));
        p.history = Some(fixture.0.join(run).join("log.json"));
        projects.push(p);
    }
    s.active = Some(projects[1].clone());
    s.catalog.items = projects;
    s.chat_bind();
    s.open_file(fixture.project());
    settle_inputs(&mut s, &ctx);
    let p = s.active.as_ref().unwrap();
    assert_eq!(p.project.as_deref(), Some(fixture.project().as_path()));
    assert!(p.db.is_none() && p.gds.is_none() && p.history.is_none());
    assert!(s.catalog.items.iter().any(|p| p.id == "first"));
    assert!(s.catalog.items.iter().any(|p| p.id == "second"));
}

#[test]
fn reload_boundary_refresh_cancels_waiting_step_and_revokes_preview() {
    let fixture = ReloadFixture::new();
    let (mut s, ctx) = fixture.studio();
    s.open_file(fixture.project());
    settle_inputs(&mut s, &ctx);
    s.submit(&ctx, "先检查 RTL 语法，然后打开验证管理器".into());
    assert!(s.chat.steps.is_some());
    s.tasks = automation::Automation::with_checked_preview();
    s.chat.draft = "请检查新版本".into();
    fixture.rewrite("module refreshed; endmodule\n");
    click_in_studio(&mut s, &ctx, "刷新");
    settle_inputs(&mut s, &ctx);
    assert!(s.summary().unwrap().contains("refreshed"));
    assert_eq!(s.chat.draft, "请检查新版本");
    assert!(s.chat.steps.is_none() && s.chat.history.is_empty());
    assert!(s.tasks.test_preview_ballot().is_none() && !s.tasks.busy());
}

#[test]
fn reload_boundary_reopen_discards_an_unread_model_reply() {
    let fixture = ReloadFixture::new();
    let (mut s, ctx) = fixture.studio();
    s.open_file(fixture.project());
    settle_inputs(&mut s, &ctx);
    add_model_question(&mut s, "帮我调出验证管理器");
    s.chat.model = true;
    let (tx, rx) = mpsc::channel();
    s.chat.pending = Some(Pending::Model("rtl", s.tasks.chat_generation(), rx));
    s.command(Command::Project(fixture.project()));
    assert!(tx.send(Ok("VERIFY".into())).is_err());
    s.chat_tick(&ctx);
    assert_eq!(s.screen, Screen::Module(Module::Rtl));
    assert!(s.chat.history.is_empty() && !s.chat.model);
}

#[test]
fn reload_boundary_project_pins_are_part_of_the_context_and_checked_on_load() {
    let fixture = ReloadFixture::new();
    let pin = fixture.rewrite("module old; endmodule\n");
    let (mut s, ctx) = fixture.studio();
    let mut p = catalog::local(&fixture.project());
    p.project_sha256 = Some(pin.clone());
    s.select_project(p.clone(), false);
    s.launch(Tool::Module(Module::Rtl));
    settle_inputs(&mut s, &ctx);
    s.submit(&ctx, "检查 RTL 语法".into());
    assert!(s.chat.history[0].result.as_ref().unwrap().is_ok());
    let new_pin = fixture.rewrite("module new; endmodule\n");
    let mut updated = p.clone();
    updated.project_sha256 = Some(new_pin);
    assert!(!same_project(&p, &updated));
    assert!(s.select_project(updated, false));
    settle_inputs(&mut s, &ctx);
    assert!(s.chat.history.is_empty() && s.summary().unwrap().contains("new"));
    assert!(s.select_project(p, false));
    settle_inputs(&mut s, &ctx);
    assert!(!s.workspace.chat_ready(s.project(), None));
    assert!(s.summary().unwrap_err().contains("快照"));
}

#[test]
fn reload_boundary_cached_module_cannot_follow_an_unrelated_database_head() {
    let fixture = ReloadFixture::new();
    let (mut s, ctx) = fixture.studio();
    let mut p = catalog::local(&fixture.project());
    let db = fixture.0.join("db");
    fs::create_dir_all(db.join("r0")).unwrap();
    let pin = sf_core::sha256::digest(&fs::read(fixture.project()).unwrap());
    let manifest=serde_json::json!({"schema":"siliconforge.revision.v1","revision":0,"stage":"init","parent":null,"data":{"project_sha256":pin,"release_allowed":false}}).to_string();
    fs::write(db.join("r0/manifest.json"), &manifest).unwrap();
    p.snapshot_head = Some(sf_core::sha256::digest(manifest.as_bytes()));
    p.db = Some(db);
    s.select_project(p.clone(), false);
    s.launch(Tool::Module(Module::Rtl));
    settle_inputs(&mut s, &ctx);
    assert!(s.summary().is_ok());
    s.submit(&ctx, "查看工程概况".into());
    let mut other = p.clone();
    other.snapshot_head = Some("1".repeat(64));
    assert!(!same_project(&p, &other));
    s.select_project(other, false);
    settle_inputs(&mut s, &ctx);
    assert!(s.chat.history.is_empty());
    assert!(!s.workspace.chat_ready(s.project(), s.db()));
    assert!(s.summary().unwrap_err().contains("快照"));
}

#[test]
fn reload_boundary_same_gds_reopen_prepares_bytes_before_replacing_canvas() {
    let fixture = ReloadFixture::new();
    let (mut s, ctx) = fixture.studio();
    let path = fixture.0.join("working.gds");
    fs::write(&path, crate::DEMO).unwrap();
    let open = |s: &mut Studio| {
        s.open_file(path.clone());
        let started = Instant::now();
        while s.loading.is_some() {
            s.poll_load(&ctx);
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        s.chat_bind();
    };
    open(&mut s);
    let old = s.app.source_sha256.clone();
    assert!(old.is_some());
    s.chat.draft = "discard old".into();
    fs::write(&path, b"corrupt").unwrap();
    open(&mut s);
    assert!(!s.message.is_empty() && s.app.source_sha256 == old);
    assert!(s.chat.draft.is_empty());
    assert!(
        !s.is_current(),
        "an unverified reopen cannot stand for the input on disk"
    );
    let bytes = fs::read(fixture.0.join("cells.gds")).unwrap();
    fs::write(&path, &bytes).unwrap();
    open(&mut s);
    assert_eq!(
        s.app.source_sha256.as_deref(),
        Some(sf_core::sha256::digest(&bytes).as_str())
    );
    assert_ne!(old, s.app.source_sha256);
    assert!(s.message.is_empty());
}

#[test]
fn reload_boundary_highlighting_the_same_row_preserves_chat_but_opening_reloads_it() {
    let fixture = ReloadFixture::new();
    fixture.rewrite("module earlier; endmodule\n");
    let (mut s, ctx) = fixture.studio();
    s.open_file(fixture.project());
    settle_inputs(&mut s, &ctx);
    s.screen = Screen::Home;
    s.chat.draft = "unfinished".into();
    fixture.rewrite("module changed; endmodule\n");
    s.command(Command::Recent(0, false));
    assert_eq!(s.chat.draft, "unfinished");
    s.command(Command::Recent(0, true));
    settle_inputs(&mut s, &ctx);
    assert!(s.chat.draft.is_empty());
    assert!(s.summary().unwrap().contains("changed"));
}

// Exercise the same panel order as the editor, without a native window.
fn dock_frame(
    s: &mut Studio,
    ctx: &Context,
    w: f32,
    events: Vec<Event>,
) -> (f32, egui::FullOutput) {
    let mut canvas = 0.;
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 600.))),
            events,
            ..Default::default()
        },
        |ctx| {
            s.editor_panels(ctx);
            canvas = ctx.available_rect().width();
            s.app.canvas(ctx);
            s.chat_tick(ctx);
        },
    );
    (canvas, out)
}
fn editor_fixture() -> (Studio, Context) {
    let mut s = start();
    let c = Context::default();
    s.appearance.configure(&c);
    s.screen = Screen::Editor;
    s.chat.open = false;
    for _ in 0..3 {
        dock_frame(&mut s, &c, 940., vec![]);
    }
    (s, c)
}
fn open_dock() -> Vec<Event> {
    vec![key(Key::J, true), release(Key::J, true)]
}
#[test]
fn focus_boundary_editor_open_and_type_in_one_frame() {
    let (mut s, c) = editor_fixture();
    let grid = s.app.grid;
    let mut events = open_dock();
    events.extend([key(Key::G, false), Event::Text("g".into())]);
    dock_frame(&mut s, &c, 940., events);
    assert_eq!(
        s.app.grid, grid,
        "grid shortcut leaked through the opening frame"
    );
    assert_eq!(s.chat.draft, "g");
}
#[test]
fn focus_boundary_ime_escape_does_not_cancel_box_gesture() {
    use egui::ImeEvent::*;
    let (mut s, c) = editor_fixture();
    dock_frame(&mut s, &c, 940., open_dock());
    dock_frame(&mut s, &c, 940., vec![Event::Text("检查".into())]);
    dock_frame(
        &mut s,
        &c,
        940.,
        vec![Event::Ime(Enabled), Event::Ime(Preedit("wang".into()))],
    );
    assert!(s.chat.preedit.is_some());
    s.app.set_tool(crate::Tool::Box);
    s.app.start = Some(crate::Point { x: 1, y: 2 });
    let esc = || vec![key(Key::Escape, false), release(Key::Escape, false)];
    dock_frame(&mut s, &c, 940., esc());
    assert!(
        s.app.tool == crate::Tool::Box && s.app.start.is_some(),
        "IME escape cancelled drawing"
    );
    assert!(s.chat.preedit.is_none());
    dock_frame(&mut s, &c, 940., vec![Event::Text("网格".into())]);
    assert_eq!(s.chat.draft, "检查网格");
    dock_frame(&mut s, &c, 940., esc());
    assert!(s.app.tool == crate::Tool::Box && s.app.start.is_some());
    dock_frame(&mut s, &c, 940., esc());
    assert!(s.app.tool == crate::Tool::Select && s.app.start.is_none());
}

#[test]
fn focus_boundary_unfocused_entry_does_not_edit_send_or_toggle() {
    for dock in [true, false] {
        let (mut s, c) = composer_fixture(dock);
        frame(
            &mut s,
            &c,
            940.,
            600.,
            vec![Event::Text("打开时序分析".into())],
        );
        let original = s.screen;
        let idle = |s: &mut Studio, events| {
            let _ = c.run(
                RawInput {
                    focused: false,
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(940., 600.))),
                    events,
                    ..Default::default()
                },
                |ctx| s.show(ctx),
            );
        };
        idle(
            &mut s,
            vec![Event::Paste("忽略".into()), key(Key::Enter, false)],
        );
        assert!(
            s.chat.history.is_empty() && s.screen == original,
            "a background frame ran a command"
        );
        assert_eq!(s.chat.draft, "打开时序分析");
        idle(&mut s, open_dock());
        assert_eq!(s.chat.open, dock);
    }
}

#[test]
fn focus_boundary_rtl_paste_on_open_targets_the_new_dock() {
    let mut s = start();
    let ctx = Context::default();
    s.appearance.configure(&ctx);
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json");
    s.active = Some(catalog::local(&p));
    s.screen = Screen::Module(Module::Rtl);
    s.chat.open = false;
    settle_inputs(&mut s, &ctx);
    let draw = |s: &mut Studio, e| frame(s, &ctx, 1050., 700., e);
    let out = draw(&mut s, vec![]);
    let pos = out
        .shapes
        .iter()
        .find_map(|a| {
            let egui::Shape::Text(t) = &a.shape else {
                return None;
            };
            let at = t.pos + vec2(16., 7.);
            (t.galley.text().contains("endmodule") && a.clip_rect.contains(at)).then_some(at)
        })
        .expect("RTL source");
    draw(&mut s, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        draw(
            &mut s,
            vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert!(ctx.wants_keyboard_input());
    let mut events = open_dock();
    events.push(Event::Paste("检查 RTL 语法".into()));
    draw(&mut s, events);
    assert_eq!(s.chat.draft, "检查 RTL 语法");
    assert!(!s.workspace.has_drafts());
}

#[test]
fn focus_boundary_minimum_canvas_with_competing_docks() {
    for assistant in [true, false] {
        let (mut s, c) = editor_fixture();
        if assistant {
            s.app.assistant.open = true;
        } else {
            s.app.review.locator.request("fixture".into());
        }
        dock_frame(&mut s, &c, 940., vec![]);
        dock_frame(&mut s, &c, 940., open_dock());
        for w in [940., 1080., 1280., 1900., 940.] {
            let (left, _) = dock_frame(&mut s, &c, w, vec![]);
            assert!(
                left >= 300.,
                "window {w}, assistant {assistant}, canvas {left}"
            );
            assert!(s.chat.open);
            assert_eq!(s.app.assistant.open, assistant);
            assert_eq!(s.app.review.locator.visible(), !assistant);
        }
    }
}

#[test]
fn focus_boundary_closing_candidate_cannot_reach_layout_shortcuts() {
    let (mut s, c) = editor_fixture();
    let grid = s.app.grid;
    dock_frame(&mut s, &c, 940., open_dock());
    dock_frame(&mut s, &c, 940., vec![Event::Text("放大版图".into())]);
    dock_frame(
        &mut s,
        &c,
        940.,
        vec![Event::Ime(egui::ImeEvent::Preedit("ge".into()))],
    );
    let mut exit = open_dock();
    exit.extend([
        key(Key::G, false),
        Event::Ime(egui::ImeEvent::Commit("格".into())),
    ]);
    dock_frame(&mut s, &c, 940., exit);
    assert_eq!(s.app.grid, grid);
    assert_eq!(s.chat.draft, "放大版图");
    let mut reopen = open_dock();
    reopen.extend([key(Key::Enter, false), release(Key::Enter, false)]);
    dock_frame(&mut s, &c, 940., reopen);
    assert!(
        s.chat.history.is_empty(),
        "reopening cannot also authorize a draft"
    );
    assert_eq!(s.chat.draft, "放大版图");
    dock_frame(&mut s, &c, 940., vec![key(Key::Enter, false)]);
    assert_eq!(s.chat.history.len(), 1);
}

#[test]
fn focus_boundary_tab_switch_and_dock_shortcut_recover_a_draft() {
    let (mut s, c) = editor_fixture();
    s.app.assistant.open = true;
    s.app.review.locator.request("fixture".into());
    dock_frame(&mut s, &c, 940., open_dock());
    dock_frame(&mut s, &c, 940., vec![Event::Text("检查".into())]);
    for label in ["DRC 定位", "AI 讨论", "Agent 对话", "DRC 定位"] {
        let (width, out) = dock_frame(&mut s, &c, 940., vec![]);
        assert!(width >= 300., "{label} {width}");
        // The header's AI toggle has the same title as the tab. Target
        // only tab labels on the row containing the DRC tab.
        let row = out
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.galley.text() == "DRC 定位").then_some(t.pos.y)
            })
            .expect("compact tab row");
        let pos = out
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let p = t.pos + t.galley.size() * 0.5;
                (t.galley.text() == label
                    && (t.pos.y - row).abs() < 4.
                    && shape.clip_rect.contains(p))
                .then_some(p)
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        dock_frame(&mut s, &c, 940., vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            dock_frame(
                &mut s,
                &c,
                940.,
                vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        dock_frame(&mut s, &c, 940., vec![]);
        assert!(s.chat.open && s.app.assistant.open && s.app.review.locator.visible());
        assert_eq!(
            c.memory(|m| m.has_focus(s.chat.input_id())),
            label == "Agent 对话"
        );
    }
    let mut resume = open_dock();
    resume.push(Event::Text("版图".into()));
    dock_frame(&mut s, &c, 940., resume);
    assert!(s.chat.open && s.app.assistant.open && s.app.review.locator.visible());
    assert_eq!(s.chat.draft, "检查版图");
    let (width, out) = dock_frame(&mut s, &c, 2200., vec![]);
    assert!(width > 500.);
    assert!(
        !out.shapes.iter().any(
            |shape| matches!(&shape.shape,egui::Shape::Text(t) if t.galley.text()=="DRC 定位")
        )
    );
}

#[test]
fn focus_boundary_compact_confirmation_is_visible_and_never_implicit() {
    for dark in [false, true] {
        let (mut s, ctx) = editor_fixture();
        s.appearance.dark = dark;
        s.appearance.configure(&ctx);
        let grid = s.app.grid;
        s.app.review.locator.request("fixture".into());
        dock_frame(&mut s, &ctx, 940., open_dock());
        s.submit(&ctx, "切换网格；放大版图".into());
        let (width, out) = dock_frame(&mut s, &ctx, 940., vec![]);
        assert!(width >= 300.);
        let center = |label: &str| {
            out.shapes
                .iter()
                .find_map(|shape| {
                    let egui::Shape::Text(t) = &shape.shape else {
                        return None;
                    };
                    let rect = Rect::from_min_size(t.pos, t.galley.size());
                    (t.galley.text() == label
                        && shape.clip_rect.contains_rect(rect)
                        && rect.bottom() < 600.)
                        .then_some(rect.center())
                })
                .unwrap_or_else(|| panic!("unreachable {label}, dark={dark}"))
        };
        let next = center("下一步  1/2");
        let cancel = center("取消");
        assert!(
            (next.y - cancel.y).abs() < 4.
                && next.x < cancel.x
                && cancel.y < center("本地 Agent").y
        );
        assert!(s.app.grid == grid && s.chat.steps.as_ref().unwrap().next == 0);
        dock_frame(&mut s, &ctx, 940., vec![Event::PointerMoved(cancel)]);
        for pressed in [true, false] {
            dock_frame(
                &mut s,
                &ctx,
                940.,
                vec![Event::PointerButton {
                    pos: cancel,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert!(s.chat.steps.is_none() && s.app.grid == grid && !s.app.dirty);
    }
}
