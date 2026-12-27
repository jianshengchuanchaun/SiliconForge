use super::*;
use std::fs;

fn click(
    ctx: &egui::Context,
    flow: &mut Automation,
    project: Option<&Path>,
    db: Option<&Path>,
    agent: bool,
    label: &str,
) -> Option<Action> {
    let mut action = None;
    let mut frame = |events| {
        let size = egui::vec2(720., 1080.);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some(output) = flow.show(ui, project, db, agent) {
                    action = Some(output);
                }
                assert!(ui.min_rect().width() <= size.x);
            });
        })
    };
    let output = frame(vec![]);
    let pos = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing button {label}"));
    for pressed in [true, false] {
        frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            },
        ]);
    }
    action
}

#[test]
fn db_without_project_never_runs_sample() {
    let mut flow = Automation {
        sample: Some("example.json".into()),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let db = Path::new("existing-db");
    assert!(click(&ctx, &mut flow, None, Some(db), true, "运行全部阶段").is_none());
    assert!(flow.job.is_none());
    assert!(
        matches!(click(&ctx, &mut flow, None, Some(db), true, "查看已有数据库"), Some(Action::OpenDb(p)) if p == db)
    );
    assert!(
        matches!(click(&ctx, &mut flow, None, Some(db), true, "载入示例"), Some(Action::Project(p)) if p == Path::new("example.json"))
    );
    assert!(!flow.busy());
}

#[test]
fn pause_and_error_stop_dispatch() {
    let ctx = egui::Context::default();
    let mut flow = Automation::default();
    let mut job = Job::new("example.json".into(), None, Path::new("output"));
    let (tx, rx) = mpsc::channel();
    job.worker = Some(Worker {
        started: Instant::now(),
        result: rx,
    });
    job.automatic = true;
    let db = job.db.clone();
    flow.job = Some(job);
    flow.pause();
    tx.send(Ok(serde_json::json!({"timing_enabled":false})))
        .unwrap();
    flow.poll(&ctx);
    assert!(!flow.busy());
    assert!(flow.output_project(Path::new("another-db")).is_none());
    assert_eq!(flow.output_project(&db), Some("example.json".into()));
    let job = flow.job.as_mut().unwrap();
    let (tx, rx) = mpsc::channel();
    job.worker = Some(Worker {
        started: Instant::now(),
        result: rx,
    });
    job.automatic = true;
    tx.send(Err("stale head".into())).unwrap();
    flow.poll(&ctx);
    assert!(!flow.busy());
    let job = flow.job.as_ref().unwrap();
    assert_eq!(job.count(), 1);
    assert_eq!(job.error.as_deref(), Some("stale head"));
}

fn wait(ctx: &egui::Context, flow: &mut Automation) {
    let started = Instant::now();
    while flow.busy() {
        flow.poll(ctx);
        assert!(started.elapsed() < Duration::from_secs(120));
        std::thread::sleep(Duration::from_millis(20));
    }
    let job = flow.job.as_ref().unwrap();
    assert_eq!(job.error, None, "job folder {}", job.db.display());
}

#[test]
#[ignore = "requires a sibling siliconforge CLI; optional SF_STUDIO_TEST_PROJECT for a timed synthetic fixture"]
fn studio_click_through_cli() {
    let project = std::env::var_os("SF_STUDIO_TEST_PROJECT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json")
        });
    let raw = fs::read(&project).unwrap();
    let timed = serde_json::from_slice::<Value>(&raw).unwrap()["timing"].is_object();
    let dir = runner::unique(&std::env::temp_dir());
    fs::create_dir(&dir).unwrap();
    let mut flow = Automation {
        parent: dir.clone(),
        sample: Some(project.clone()),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let action = click(&ctx, &mut flow, None, None, true, "运行全部阶段");
    assert!(matches!(action,Some(Action::Project(p)) if p == project));
    wait(&ctx, &mut flow);
    let job = flow.job.as_ref().unwrap();
    assert_eq!(job.count(), if timed { 6 } else { 5 });
    let s = job.status.clone().unwrap();
    let db = job.db.clone();
    assert_eq!(s["next"], "verify");
    assert_eq!(s["verification"]["drc"], "NOT_RUN");
    assert_eq!(s["release_allowed"], false);
    assert!(
        s["history"].as_array().unwrap()[1..]
            .iter()
            .all(|row| row["actor"] == "studio-agent")
    );
    assert!(runner::step(&db, &s, true).is_err());
    assert!(!db.join(format!("r{}", job.count())).exists());
    assert!(runner::init(&project, db.parent().unwrap()).is_err());
    assert!(runner::init(&project, &runner::unique(&db)).is_err());
    let action = click(&ctx, &mut flow, Some(&project), None, true, "打开本轮 GDS");
    let Some(Action::Result { db: path, gds }) = action else {
        panic!("missing handoff")
    };
    assert_eq!(db, path);
    assert_eq!(flow.output_project(&db), Some(project.clone()));
    assert_eq!(
        s["layout_sha256"],
        sf_core::sha256::digest(&fs::read(gds).unwrap())
    );
    if timed {
        assert!(s["timing"]["status"].is_string());
        assert!(db.join("r5/routing.spef").is_file());
    }
    println!(
        "automatic  {}  {}  GDS {}  STA {}  setup {}  hold {}  {}",
        s["top"],
        s["stage"],
        s["layout_sha256"],
        s["timing"]["status"],
        s["timing"]["setup"]["wns_ns"],
        s["timing"]["hold"]["wns_ns"],
        s["verification"]
    );
    // A second run takes one engineer step at a time, then resumes with
    // a single agent stage. Stale input cannot cause another revision.
    click(
        &ctx,
        &mut flow,
        Some(&project),
        None,
        false,
        "新一轮 · 执行输入快照",
    );
    wait(&ctx, &mut flow);
    let next = flow.job.as_ref().unwrap();
    assert_ne!(next.db, db);
    assert_eq!(next.count(), 1);
    let init = next.status.clone().unwrap();
    click(&ctx, &mut flow, Some(&project), None, false, "执行下一阶段");
    wait(&ctx, &mut flow);
    let next = flow.job.as_ref().unwrap();
    assert_eq!(next.count(), 2);
    assert_eq!(
        next.status.as_ref().unwrap()["history"][1]["actor"],
        "studio-engineer"
    );
    assert!(runner::step(&next.db, &init, false).is_err());
    click(&ctx, &mut flow, Some(&project), None, true, "布局");
    click(&ctx, &mut flow, Some(&project), None, true, "继续运行");
    wait(&ctx, &mut flow);
    let next = flow.job.as_ref().unwrap();
    assert_eq!(next.count(), 3);
    assert_eq!(
        next.status.as_ref().unwrap()["history"][2]["actor"],
        "studio-agent"
    );
    // A chat preview must not dispatch through the old quick-run path.
    // Only approval on the task tab starts a separate, pinned native run.
    let plan = flow.chat_plan(Some(&project), "只跑到布局").unwrap();
    assert!(plan.contains("尚未执行") && !flow.busy());
    click(&ctx, &mut flow, Some(&project), None, true, "开始执行");
    assert!(flow.busy());
    wait(&ctx, &mut flow);
    flow.hub.assert_team_completed();
    assert!(
        flow.chat_status_for(Some(&project), None)
            .contains("原生主控 · r2 · 布局 · LOCAL_COMPLETE")
    );
    assert_eq!(flow.job.as_ref().unwrap().count(), 3);
    assert_eq!(fs::read(&project).unwrap(), raw);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn agent_hub_tabs_and_no_implicit_launch() {
    let ctx = egui::Context::default();
    let mut flow = Automation::default();
    for label in [
        "连接管理",
        "启动 GGUF 模型",
        "运行记录",
        "任务编排",
        "副本演练",
        "生成计划",
    ] {
        click(&ctx, &mut flow, None, None, true, label);
    }
    assert!(!flow.busy());
    assert!(flow.job.is_none());
}
#[test]
#[ignore = "requires a packaged CLI and explicit local Codex, GGUF and llama-server paths"]
fn agent_hub_local_team() {
    let ctx = egui::Context::default();
    let dir = runner::unique(&std::env::temp_dir());
    let mut flow = Automation {
        parent: dir.clone(),
        ..Default::default()
    };
    let project = flow
        .sample
        .clone()
        .expect("installed public counter32 project");
    flow.hub.team_fixture();
    for label in [
        "连接管理",
        "测试并连接",
        "启动并测试",
        "任务编排",
        "全流程验证",
        "生成计划",
        "开始执行",
    ] {
        click(&ctx, &mut flow, Some(&project), None, true, label);
        let time = Instant::now();
        while flow.busy() {
            flow.poll(&ctx);
            assert!(time.elapsed() < Duration::from_secs(180));
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    flow.hub.assert_team_completed();
    let root = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let receipt: Value =
        serde_json::from_slice(&fs::read(root.join("agent-run.json")).unwrap()).unwrap();
    assert_eq!(receipt["controller"], "codex-app-server");
    assert_eq!(receipt["votes"][0]["role"], "qwen");
    assert_eq!(receipt["votes"][0]["vote"], "APPROVE");
    assert_eq!(receipt["revision"], 5);
    assert_eq!(receipt["model_turns"], 6);
    assert_eq!(receipt["suite"]["logic"], "PASS");
    assert_eq!(receipt["release_allowed"], false);
    assert_eq!(flow.output_project(&root.join("db")), Some(project));
    fs::remove_dir_all(dir).unwrap();
}
