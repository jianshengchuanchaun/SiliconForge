use super::*;
use serde_json::json;
use sf_core::sha256::digest;

#[test]
fn pass_requires_both_physical_and_timing_evidence() {
    let mut item = records::Record {
        path: PathBuf::new(),
        data: json!({"outcome":"CHECKED","checked":{
            "drc":{"status":"PASS"},"lvs":{"status":"PASS"},"erc":{"status":"PASS"}}}),
        sha: String::new(),
        trial: Some(0),
        sta: None,
        post: Postfill::default(),
        modified: 0,
    };
    assert_eq!(item.state(0), "物理通过 · STA 未记录");
    for (s, expected) in [
        ("PASS", "四项通过"),
        ("INCONCLUSIVE", "物理通过 · STA 待确认"),
        ("FAIL", "有报错"),
    ] {
        item.sta = Some(s.into());
        assert_eq!(item.state(0), expected);
    }
    item.sta = Some("PASS".into());
    item.post = Postfill::Missing;
    assert_eq!(item.state(0), "物理通过 · 未做填充后 STA");
    item.post = Postfill::Invalid("changed".into());
    assert_eq!(item.state(0), "填充后报告异常");
    for (s, expected) in [
        ("INCONCLUSIVE", "物理通过 · 填充后 STA 待确认"),
        ("FAIL", "有报错"),
        ("PASS", "四项通过"),
    ] {
        item.post = Postfill::Checked {
            status: s.to_string(),
            cap: 0,
            slew: 0,
            clamped: 0,
            delta_ff: 1.5,
        };
        assert_eq!(item.state(0), expected);
    }
    item.data["checked"]["erc"]["status"] = json!("FAIL");
    assert_eq!(item.state(0), "有报错");
}

#[test]
#[ignore = "requires a verified block and sibling postfill report"]
fn replay_postfill_manager_and_review() {
    let db = PathBuf::from(std::env::var_os("SF_STUDIO_REPLAY_DB").unwrap());
    let raw = fs::read(db.parent().unwrap().join("postfill/manifest.json")).unwrap();
    let m: Value = serde_json::from_slice(&raw).unwrap();
    let p = catalog::output(db.clone(), None, None);
    let rows = records::discover(std::slice::from_ref(&p), &[]);
    assert_eq!(rows.tasks.len(), 1, "{:?}", rows.warnings);
    let rec = &rows.tasks[0];
    if let Postfill::Invalid(reason) = &rec.post {
        panic!("{reason}");
    }
    assert_eq!(rec.sta.as_deref(), m["pre"]["status"].as_str());
    assert_eq!(rec.post.label(), m["post"]["status"]);
    if m["post"]["status"] != "PASS" {
        assert_ne!(rec.state(0), "四项通过");
    }
    let direct = Postfill::review(&db, &m, true);
    assert_eq!(direct.label(), rec.post.label());
    let row = json!({"filled":true,"db_head":m["binding"]["verify_head"],"run_id":rec.id(),
        "checked_sha256":rec.layout(),"checks":{"sta":{"status":rec.sta}}});
    assert_eq!(Postfill::review(&db, &row, false).label(), rec.post.label());
    let ctx = egui::Context::default();
    let details = ctx.run(Default::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            rec.post.show(ui);
        });
    });
    assert!(
        details
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,egui::Shape::Text(t)
        if t.galley.text().contains(rec.post.label())))
    );
    let mut stale = row;
    stale["db_head"] = json!(digest(b"wrong head"));
    assert!(matches!(
        Postfill::review(&db, &stale, false),
        Postfill::Invalid(_)
    ));
    eprintln!(
        "{} -> {} / {}",
        rec.sta.as_deref().unwrap(),
        rec.post.label(),
        rec.state(0)
    );
}

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("sf-verify-{name}-{}-{t}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn write(&self, path: &str, data: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        path
    }
    fn scan(&self) -> Listing {
        records::discover(&[], std::slice::from_ref(&self.0))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn report(id: &str) -> Value {
    let sha = digest(b"layout");
    json!({"schema":"siliconforge.signoff.v1","run_id":id,"scope":"full_chip","mode":"drc","cell":"TOP",
        "kit":{"reference_sha256":sha,"profile_sha256":digest(b"tech"),"stack":"M4","kit":"Demo"},
        "outcome":"CHECKED","release_allowed":false,
        "checked":{"layout_sha256":sha,"report_sha256":{"drc.summary":digest(b"summary")},
            "drc":{"status":"PASS","count":0,"evidence":{"primary":"TOP","executed_rules_sha256":digest(b"rules")}},
            "lvs":{"status":"NOT_RUN","count":null}}})
}

fn db_fixture(f: &Fixture, timed: bool) -> Project {
    let db = f.0.join("db");
    f.write("db/r0/manifest.json", "{}");
    let r = if timed { 6 } else { 5 };
    let layout = digest(b"layout");
    let project = digest(b"project");
    let mapped = digest(b"mapped");
    let routed = digest(b"routed");
    let source = digest(b"source");
    let format = "siliconforge.revision.v1";
    let stream=json!({"schema":format,"revision":4,"stage":"stream",
         "data":{"layout_sha256":routed,"project_sha256":project,"release_allowed":false,"summary":{"mapped_sha256":mapped}},
         "files":{"artifacts/layout.gds":routed}}).to_string();
    f.write("db/r4/artifacts/layout.gds", "routed");
    f.write("db/r4/manifest.json", &stream);
    let mut head = digest(stream.as_bytes());
    let mut data = json!({"release_allowed":false,"checked_sha256":layout,"layout_sha256":routed,"project_sha256":project,
        "summary":{"top":"TOP"},"verification":{"run_id":"sf-example","source_sha256":source,
         "stack":"M4","drc":"PASS","drc_count":0,"erc":"PASS","erc_count":0,"lvs":"PASS","lvs_count":0}});
    if timed {
        let timing = json!({"schema":"siliconforge.sta.v1","status":"INCONCLUSIVE","top":"TOP",
             "release_allowed":false,"mapped_sha256":mapped,"sdc_sha256":digest(b"sdc"),"library_sha256":digest(b"lib"),
             "binding":{"stage":"pre_fill_routing","stream_head":head,"project_sha256":project,"layout_sha256":routed,
              "mapped_sha256":mapped,"sdc_sha256":digest(b"sdc"),"library_sha256":digest(b"lib")}});
        f.write("db/r5/timing.json", &timing.to_string());
        let sta=json!({"schema":format,"revision":5,"stage":"sta","parent":head,"data":{"release_allowed":false,
             "timing":timing},"files":{"timing.json":digest(timing.to_string().as_bytes())}}).to_string();
        f.write("db/r5/manifest.json", &sta);
        head = digest(sta.as_bytes());
        data["timing"] = timing;
    }
    let mut result = report("sf-example");
    result["scope"] = json!("hierarchical_block");
    result["mode"] = json!("both");
    result["kit"]["source_sha256"] = json!(source);
    for k in ["lvs", "erc"] {
        result["checked"][k] = json!({"status":"PASS","count":0});
    }
    let dir = format!("db/r{r}");
    let mut files = json!({"input.gds":layout,"source.cdl":source});
    for name in [
        "drc.summary",
        "lvs.report",
        "ERC_results.asc",
        "ERC_results.rep",
    ] {
        let path = format!("checked/{name}");
        f.write(&format!("{dir}/{path}"), name);
        let hash = json!(digest(name.as_bytes()));
        result["checked"]["report_sha256"][name] = hash.clone();
        files[path] = hash;
    }
    f.write(&format!("{dir}/source.cdl"), "source");
    f.write(&format!("{dir}/input.gds"), "layout");
    let raw = result.to_string();
    f.write(&format!("{dir}/result.json"), &raw);
    files["result.json"] = json!(digest(raw.as_bytes()));
    f.write(
        &format!("{dir}/manifest.json"),
        &json!({"schema":format,"stage":"verify","parent":head,"revision":r,
         "data":data,"files":files})
        .to_string(),
    );
    catalog::output(db, None, None)
}

#[test]
fn verified_untimed_revision_opens_checked_gds_and_never_invents_sta() {
    let f = Fixture::new("untimed");
    let p = db_fixture(&f, false);
    assert_eq!(p.gds, Some(f.0.join("db/r5/input.gds")));
    assert_eq!(p.review, Some(f.0.join("db/r5/result.json")));
    let rows = records::discover(std::slice::from_ref(&p), &[]);
    assert_eq!(rows.tasks.len(), 1, "{:?}", rows.warnings);
    assert!(rows.tasks[0].sta.is_none());
    f.write("db/r5/input.gds", "changed");
    assert!(
        records::discover(std::slice::from_ref(&p), &[])
            .tasks
            .is_empty()
    );
}

#[test]
fn candidate_without_history_must_have_intact_timing_and_physical_evidence() {
    let f = Fixture::new("timed");
    let p = db_fixture(&f, true);
    assert_eq!(p.gds, Some(f.0.join("db/r6/input.gds")));
    assert!(p.history.is_none());
    let scan = || records::discover(std::slice::from_ref(&p), &[]);
    let rows = scan();
    assert_eq!(rows.tasks.len(), 1, "{:?}", rows.warnings);
    assert_eq!(rows.tasks[0].sta.as_deref(), Some("INCONCLUSIVE"));
    assert_eq!(rows.tasks[0].post.label(), "未提取");
    f.write("postfill/manifest.json", "{}");
    let broken = scan();
    assert_eq!(broken.tasks[0].state(0), "填充后报告异常");
    assert_eq!(broken.tasks[0].sta.as_deref(), Some("INCONCLUSIVE"));
    for path in [
        "db/r5/timing.json",
        "db/r5/manifest.json",
        "db/r4/manifest.json",
        "db/r6/checked/drc.summary",
        "db/r6/result.json",
    ] {
        let original = fs::read_to_string(f.0.join(path)).unwrap();
        f.write(path, "{}");
        assert!(scan().tasks.is_empty(), "{path}");
        f.write(path, &original);
    }
}

#[test]
fn older_heartbeat_is_not_a_result_and_completion_replaces_it() {
    let f = Fixture::new("progress");
    let mut p = json!({"run_id":"sf-test","timestamp":1000,"ops":44,"total":50,"kind":"drc","log_age_s":600});
    f.write("sf-test/progress.json", &p.to_string());
    let listing = f.scan();
    let item = &listing.tasks[0];
    assert!(!item.final_report());
    assert_eq!(item.state(900), "时钟偏差");
    assert_eq!(item.state(1010), "日志停更");
    assert_eq!(item.state(1100), "心跳过期");
    f.write("sf-test/result.json", &report("sf-test").to_string());
    let listing = f.scan();
    assert_eq!(listing.tasks.len(), 1);
    assert!(listing.tasks[0].final_report());
    p["ops"] = json!(60);
    f.write("sf-test/progress.json", &p.to_string());
    assert_eq!(f.scan().warnings.len(), 1);
}

#[test]
fn build_output_is_not_a_check_and_submitted_carries_no_verdict() {
    let f = Fixture::new("submitted");
    let stream = f.write(
        "trial-0/build/result.json",
        r#"{"schema":"siliconforge.fabric-result.v1"}"#,
    );
    f.write(
        "submitted.json",
        r#"{"run_id":"sf-test","top":"TOP","mode":"drc","started":100}"#,
    );
    let listing = f.scan();
    assert!(listing.warnings.is_empty());
    assert_eq!(listing.tasks.len(), 1);
    assert_eq!(listing.tasks[0].state(500), "SUBMITTED");
    assert!(!listing.tasks[0].final_report());
    assert_eq!(records::discover(&[], &[stream]).warnings.len(), 1);
    f.write(
        "trial-0/sf-test/result.json",
        &report("sf-test").to_string(),
    );
    let listing = f.scan();
    assert_eq!(listing.tasks.len(), 1);
    assert!(listing.tasks[0].final_report());
}

#[test]
fn explicit_ssh_snapshot_supersedes_old_progress_but_not_a_checked_result() {
    let f = Fixture::new("snapshot");
    let old = json!({"run_id":"sf-test","timestamp":100,"kind":"drc"});
    f.write("original/sf-test/progress.json", &old.to_string());
    let mut sample = json!({"schema":"siliconforge.monitor-progress.v1","source":"ssh","run_id":"sf-test",
        "timestamp":120,"kind":"drc","pid":12,"state":"LOG_STALE","log_age_s":420,"release_allowed":false});
    let path = "live/sf-test/progress.json";
    f.write(path, &sample.to_string());
    let rows = f.scan().tasks;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state(121), "运行中 · 日志停更");
    assert_eq!(rows[0].state(500), "心跳过期");
    sample["state"] = json!("PAUSED");
    f.write(path, &sample.to_string());
    let rows = f.scan().tasks;
    assert_eq!(rows[0].state(121), "已暂停");
    assert!(!rows[0].final_report());
    assert_eq!(rows[0].state(500), "心跳过期");
    sample["state"] = json!("RECEIPT_READY");
    sample["pid"] = Value::Null;
    f.write(path, &sample.to_string());
    let rows = f.scan().tasks;
    assert_eq!(rows[0].state(500), "有回执待收取");
    assert!(!rows[0].final_report());
    f.write(
        "original/sf-test/result.json",
        &report("sf-test").to_string(),
    );
    let rows = f.scan().tasks;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].final_report());
}

#[test]
fn verify_checks_actual_files_and_rejects_changed_report() {
    let f = Fixture::new("files");
    let file = f.write("result.json", &report("example").to_string());
    let p = Project {
        gds: Some(f.write("input.gds", "layout")),
        profile: Some(f.write("profile.json", "tech")),
        ..Default::default()
    };
    f.write("checked/drc.summary", "summary");
    let row = f.scan().tasks.remove(0);
    records::verify(&file, &row.sha, &p).unwrap();
    f.write("input.gds", "other");
    assert!(
        records::verify(&file, &row.sha, &p)
            .unwrap_err()
            .contains("input.gds")
    );
    f.write("input.gds", "layout");
    f.write("checked/drc.summary", "other");
    assert!(
        records::verify(&file, &row.sha, &p)
            .unwrap_err()
            .contains("drc.summary")
    );
    f.write("result.json", &report("new").to_string());
    assert!(records::verify(&file, &row.sha, &p).is_err());
}

#[test]
fn incompatible_runs_and_unsafe_history_cannot_be_applied() {
    let f = Fixture::new("invalid");
    f.write("sf-first/result.json", &report("sf-first").to_string());
    let mut second = report("sf-next");
    f.write("sf-next/result.json", &second.to_string());
    let rows = f.scan().tasks;
    assert!(comparable(&rows[0], &rows[1]));
    second["kit"]["stack"] = json!("other");
    f.write("sf-next/result.json", &second.to_string());
    let rows = f.scan().tasks;
    assert!(!comparable(&rows[0], &rows[1]));
    let p = Project {
        gds: Some("input.gds".into()),
        gds_sha256: Some(digest(b"wrong")),
        ..Default::default()
    };
    assert!(!rows[0].candidate(&p));
    second["checked"]["drc"]["count"] = json!(1);
    f.write("sf-next/result.json", &second.to_string());
    f.write(
        "history.json",
        &json!({"schema":"siliconforge.counter-history.v1","release_allowed":false,
        "steps":[{"report":"../other/result.json"}]})
        .to_string(),
    );
    let listing = f.scan();
    assert_eq!(listing.tasks.len(), 1);
    assert_eq!(listing.warnings.len(), 2);
}

#[test]
fn dashboard_handles_light_and_dark_without_loading_layout() {
    let f = Fixture::new("ui");
    let path = f.write("result.json", &report("test").to_string());
    let mut manager = Manager {
        paused: true,
        listing: f.scan(),
        selected: Some(path),
        refreshed: Some(Instant::now()),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    for (width, theme) in [
        (1080., egui::Visuals::light()),
        (650., egui::Visuals::dark()),
    ] {
        ctx.set_visuals(theme);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 820.),
            )),
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    assert!(manager.show(ui, None, &[], &[]).is_none());
                    assert!(
                        ui.min_rect().width() <= width,
                        "{} exceeds {width}",
                        ui.min_rect().width()
                    );
                });
            });
        });
        assert!(!out.shapes.is_empty());
        assert!(manager.scan.is_none());
        assert!(matches!(manager.proof, Proof::Idle));
    }
}
