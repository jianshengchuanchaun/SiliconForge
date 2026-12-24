use super::*;
use serde_json::json;

#[test]
fn search_results_keep_the_review_color_in_both_themes() {
    let ctx = egui::Context::default();
    for theme in [egui::Visuals::dark(), egui::Visuals::light()] {
        ctx.set_visuals(theme);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for status in ["CLOSED", "IMPROVED", "REVIEW", "REJECTED"] {
                    assert_eq!(report_color(ui, status), ui.visuals().warn_fg_color);
                }
                assert_eq!(
                    report_color(ui, "CHECKS_PASSED"),
                    crate::theme::color(ui, crate::ACCENT)
                );
            });
        });
    }
}

#[test]
fn postfill_driven_search_is_local_and_keeps_candidate_scope() {
    let mut reply = json!({"schema":"siliconforge.timing-tuning.v1",
        "release_allowed":false,"scope":"post_fill_driven_search","status":"IMPROVED"});
    assert!(!Job::TunePostfill.external());
    assert!(Job::TunePostfill.local_search());
    check_result(&reply, Job::TunePostfill).unwrap();
    reply["scope"] = json!("pre_fill_timing_only");
    assert!(check_result(&reply, Job::TunePostfill).is_err());
    assert!(check_result(&reply, Job::Tune).is_ok());
}

#[test]
fn prefill_verdict_cannot_override_missing_or_unbound_postfill() {
    let mut review = Review {
        baseline: Postfill::Missing,
        ..Default::default()
    };
    let mut report = json!({"status":"CHECKS_PASSED","baseline":{"filled":true}});
    assert_eq!(review.status(&report), "REVIEW");
    review.baseline = Postfill::Invalid("changed".into());
    assert_eq!(review.status(&report), "REVIEW");
    report["candidate"] = json!({"filled":true});
    report["status"] = json!("IMPROVED");
    review.candidate = Postfill::Checked {
        status: "INCONCLUSIVE".into(),
        cap: 0,
        slew: 1,
        clamped: 0,
        delta_ff: 5.,
    };
    assert_eq!(review.status(&report), "REVIEW");
    report["status"] = json!("REJECTED");
    assert_eq!(review.status(&report), "REJECTED");
}

#[test]
fn postfill_requires_estimate_and_pending_review() {
    let ok = json!({"schema":"siliconforge.postfill.v1","estimated":true,
        "release_allowed":false,"waivers_applied":0,"human_approval":"PENDING",
        "binding":{"stage":"post_fill_estimate"},"post":{"status":"INCONCLUSIVE"}});
    check_result(&ok, Job::Postfill).unwrap();
    assert!(check_result(&ok, Job::Tune).is_err());
    assert!(!Job::Postfill.external());
    for key in [
        "estimated",
        "binding",
        "post",
        "human_approval",
        "release_allowed",
    ] {
        let mut bad = ok.clone();
        bad[key] = Value::Null;
        assert!(check_result(&bad, Job::Postfill).is_err());
    }
}

#[test]
fn retries_require_explicit_authorization_and_cannot_release() {
    let mut app = Closure::default();
    for kind in [Job::Auto, Job::Repair] {
        assert!(
            app.run(kind, Path::new("."), None)
                .unwrap_err()
                .contains("授权")
        );
        assert!(!app.busy());
        assert!(app.output.is_none());
        let ok = json!({"schema":"siliconforge.verification-feedback.v1",
            "human_approval":"PENDING", "waivers_applied":0, "release_allowed":false});
        check_result(&ok, kind).unwrap();
        for (key, value) in [
            ("waivers_applied", json!(1)),
            ("human_approval", json!("APPROVED")),
            ("release_allowed", json!(true)),
        ] {
            let mut bad = ok.clone();
            bad[key] = value;
            assert!(check_result(&bad, kind).is_err());
        }
        assert!(check_result(&ok, Job::Tune).is_err());
    }
}

#[test]
#[ignore = "requires an adjacent CLI, SF_STUDIO_VERIFIED_DB and SF_STUDIO_REVIEW_OUT"]
fn inspect_from_studio_reads_original_reports_without_submitting() {
    let db = PathBuf::from(std::env::var_os("SF_STUDIO_VERIFIED_DB").unwrap());
    let out = PathBuf::from(std::env::var_os("SF_STUDIO_REVIEW_OUT").unwrap());
    assert!(out.is_dir() && db.is_absolute() && out.is_absolute());
    let project = catalog::output(db.clone(), None, None);
    let mut app = Closure {
        directory: Some(out),
        ..Default::default()
    };
    let ctx = egui::Context::default();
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
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    assert!(app.show(ui, Some(&project), false).is_none());
                });
            },
        )
    };
    let _ = frame(vec![]);
    let screen = frame(vec![]);
    let pos = screen
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == Job::Inspect.title() => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("inspect control");
    for pressed in [true, false] {
        let _ = frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    assert!(app.busy(), "{}", app.error);
    let start = Instant::now();
    while app.busy() {
        assert!(start.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(50));
        app.poll(&ctx);
    }
    assert!(app.error.is_empty(), "{}", app.error);
    let report = app.result.unwrap();
    assert_eq!(report["release_allowed"], false);
    assert!(report["baseline"]["run_id"].is_string());
    assert!(report["baseline"]["checks"]["erc"]["status"].is_string());
    assert_eq!(
        report,
        serde_json::from_slice::<Value>(&std::fs::read(app.output.unwrap()).unwrap()).unwrap()
    );
    assert!(!app.confirm && app.adapter.is_none());
}
