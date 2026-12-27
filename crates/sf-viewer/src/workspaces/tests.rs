use super::*;
use std::fs;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json")
}

#[test]
fn copies_are_independent_and_file_changes_are_rejected() {
    let source = example();
    let loaded = data::load(Some(&source), None).unwrap();
    let mut draft = Draft::new(&loaded.inputs);
    draft.rtl.push_str("\n// Independent copy\n");
    draft.sites += 4;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temp = std::env::temp_dir().join(format!("sf-workspaces-{}-{stamp}", std::process::id()));
    let path = loaded.inputs.save(&temp, &draft).unwrap();
    let copy = data::load(Some(&path), None).unwrap();
    assert_eq!(copy.inputs.rtl, draft.rtl);
    assert_eq!(copy.inputs.tech["row_sites"], draft.sites);
    assert_ne!(copy.inputs.sha, loaded.inputs.sha);
    assert!(copy.inputs.save(&temp, &draft).is_err());
    assert_eq!(
        data::load(Some(&source), None).unwrap().inputs.rtl,
        loaded.inputs.rtl
    );
    fs::write(temp.join("counter.v"), "module changed; endmodule").unwrap();
    assert!(data::load(Some(&path), None).is_err());
    let mut p = copy.inputs.project;
    let hash = p["sha256"]
        .as_object_mut()
        .unwrap()
        .remove("counter.v")
        .unwrap();
    p["rtl"] = "../counter.v".into();
    p["sha256"]["../counter.v"] = hash;
    fs::write(&path, p.to_string()).unwrap();
    assert!(data::load(Some(&path), None).is_err());
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn refuses_to_mix_unrelated_results() {
    let path = example();
    let view = data::load(Some(&path), path.parent()).unwrap();
    assert!(view.db_error.is_some());
    assert!(view.results.synth.is_null());
    assert!(view.results.cells.is_empty());
    assert!(!view.inputs.rtl.is_empty());
}

fn render(mut view: Workspaces) {
    let context = egui::Context::default();
    let project = view.project.clone();
    let db = view.db.clone();
    for module in [
        Module::Rtl,
        Module::Synthesis,
        Module::Floorplan,
        Module::Placement,
        Module::Cts,
        Module::Routing,
        Module::Timing,
        Module::Verification,
    ] {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(720., 470.),
            )),
            ..Default::default()
        };
        let output = context.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                assert!(
                    view.show(ui, module, project.as_deref(), db.as_deref())
                        .is_none()
                );
                assert!(
                    ui.min_rect().width() <= width + 1.,
                    "{module:?} page expanded to {}",
                    ui.min_rect().width()
                );
            });
        });
        assert!(!output.shapes.is_empty());
        assert!(!view.dirty);
        assert!(view.pending.is_none());
    }
}

#[test]
fn all_modules_render_with_only_a_source_project() {
    let source = example();
    let loaded = data::load(Some(&source), None).unwrap();
    render(Workspaces {
        project: Some(source),
        draft: Draft::new(&loaded.inputs),
        loaded: Some(loaded),
        ..Default::default()
    });
}

#[test]
#[ignore = "requires a timed design and a successful wrong-gate repair beside it"]
fn replay_verification_links() {
    let db = PathBuf::from(std::env::var_os("SF_STUDIO_REPLAY_DB").unwrap());
    let loaded = data::load(None, Some(&db)).unwrap();
    assert!(loaded.db_error.is_none(), "{:?}", loaded.db_error);
    for (folder, result) in &loaded.results.receipts {
        let report = result
            .as_ref()
            .unwrap_or_else(|e| panic!("{} {e}", folder.display()));
        eprintln!("{} {}", report["stage"], report["status"]);
    }
    let report = loaded
        .results
        .receipts
        .iter()
        .find(|(dir, _)| dir.ends_with("diagnostic-wrong-gate"))
        .unwrap()
        .1
        .as_ref()
        .unwrap();
    let issue = &report["findings"][0];
    let line = issue["rtl_line"].as_u64().unwrap();
    let label = format!("RTL  第 {line} 行");
    let bbox = issue["bbox_dbu"].clone();
    let mut view = Workspaces {
        db: Some(db.clone()),
        draft: Draft::new(&loaded.inputs),
        loaded: Some(loaded),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let frame = |view: &mut Workspaces, events| {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280., 1800.),
            )),
            ..Default::default()
        };
        let mut action = None;
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                action = view.show(ui, Module::Verification, None, Some(&db));
            });
        });
        (out, action)
    };
    let click = |view: &mut Workspaces, text: &str| {
        // Let wrapped controls and the results grid settle before hit testing.
        frame(view, vec![]);
        frame(view, vec![]);
        let (out, _) = frame(view, vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.pos + t.galley.rows[0].rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing link {text}"));
        frame(view, vec![egui::Event::PointerMoved(pos)]);
        let mut result = None;
        for pressed in [true, false] {
            result = frame(
                view,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            )
            .1;
        }
        result
    };
    assert!(matches!(click(&mut view, &label), Some(Action::JumpRtl)));
    let (start, end) = view.form.outline.unwrap();
    assert!(end > start);
    assert_eq!(
        view.draft
            .rtl
            .chars()
            .take(start)
            .filter(|c| *c == '\n')
            .count()
            + 1,
        line as usize
    );
    let Some(Action::JumpLayout(data)) = click(&mut view, "定位版图") else {
        panic!("missing layout action")
    };
    let actual: serde_json::Value = serde_json::from_str(&data).unwrap();
    assert_eq!(actual["bbox_dbu"], bbox);
    assert_eq!(
        actual["layout_sha256"],
        view.loaded.as_ref().unwrap().results.layout_pin
    );
}

// Optional local replay. Tests distributed with the viewer contain no private
// paths or customer inputs. Set SF_STUDIO_REPLAY_DB to an existing timed DB.
#[test]
#[ignore = "requires a completed timed sample database"]
fn replay_engineer_views() {
    let db = PathBuf::from(std::env::var_os("SF_STUDIO_REPLAY_DB").unwrap());
    let loaded = data::load(None, Some(&db)).unwrap();
    assert!(loaded.db_error.is_none(), "{:?}", loaded.db_error);
    let r = &loaded.results;
    assert_eq!(r.revision, 5);
    assert!(!r.timing.is_null());
    assert!(r.postfill_error.is_none(), "{:?}", r.postfill_error);
    if db.parent().unwrap().join("postfill").exists() {
        let p = r.postfill.as_ref().expect("missing post-fill report");
        assert_eq!(p.timing["binding"]["stage"], "post_fill_estimate");
        assert_eq!(p.timing["estimated"], true);
        assert_eq!(p.timing["release_allowed"], false);
        eprintln!(
            "post-fill {} +{} fF, {} slew violations",
            p.timing["status"], p.delta_ff, p.timing["max_slew_violations"]
        );
    }
    assert!(!r.cells.is_empty() && !r.nets.is_empty());
    eprintln!(
        "{} active instances, {} routed nets, {} timing corners",
        r.cells.len(),
        r.nets.len(),
        r.timing["corners"].as_array().map_or(0, Vec::len)
    );
    render(Workspaces {
        db: Some(db),
        draft: Draft::new(&loaded.inputs),
        loaded: Some(loaded),
        ..Default::default()
    });
}

mod chat {
    use super::*;
    use ChatAction::*;
    use serde_json::json;

    fn workspace() -> Workspaces {
        let path = example();
        let d = data::load(Some(&path), None).unwrap();
        Workspaces {
            project: Some(path),
            draft: Draft::new(&d.inputs),
            loaded: Some(d),
            ..Default::default()
        }
    }

    #[test]
    fn reload_boundary_old_reader_is_dropped_and_drafts_are_scoped_to_the_pin() {
        let mut w = workspace();
        let ctx = egui::Context::default();
        let p = example();
        let (tx, rx) = mpsc::channel();
        w.pending = Some(rx);
        w.dirty = true;
        w.draft.rtl = "module private_draft; endmodule".into();
        w.bind_project(None);
        assert!(tx.send(Err("expired".into())).is_err());
        assert!(w.has_drafts() && w.draft.rtl.is_empty());
        let present = |w: &mut Workspaces, mut d: data::Loaded, foreign: bool| {
            if foreign {
                d.inputs.sha = "a".repeat(64);
            }
            let (tx, rx) = mpsc::channel();
            w.project = Some(p.clone());
            w.pending = Some(rx);
            assert!(tx.send(Ok(d)).is_ok());
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    w.show(ui, Module::Rtl, Some(&p), None);
                });
            });
        };
        present(&mut w, data::load(Some(&p), None).unwrap(), true);
        assert!(!w.dirty && !w.draft.rtl.contains("private_draft"));
        w.bind_project(None);
        present(&mut w, data::load(Some(&p), None).unwrap(), false);
        assert!(w.dirty && w.draft.rtl.contains("private_draft") && w.parked.is_empty());
    }

    #[test]
    fn reload_boundary_superseded_save_never_switches_the_new_workspace() {
        let mut w = workspace();
        w.dirty = true;
        let (tx, rx) = mpsc::channel();
        w.saving = Some(rx);
        w.bind_project(None);
        assert!(tx.send(Ok("previous/project.json".into())).is_err());
        assert!(w.has_drafts() && !w.saving());
    }

    #[test]
    fn reload_boundary_reader_rechecks_input_and_stage_bytes_before_delivery() {
        let raw = data::load(Some(&example()), None).unwrap();
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("sf-reload-{}-{stamp}", std::process::id()));
        let project = raw.inputs.save(&dir, &Draft::new(&raw.inputs)).unwrap();
        let db = dir.join("db");
        fs::create_dir_all(db.join("r0")).unwrap();
        let pin = sf_core::sha256::digest(&fs::read(&project).unwrap());
        let manifest=json!({"schema":"siliconforge.revision.v1","revision":0,"stage":"init","data":{"project_sha256":pin,"release_allowed":false}}).to_string();
        let revision = db.join("r0/manifest.json");
        fs::write(&revision, &manifest).unwrap();
        let loaded = data::load(Some(&project), Some(&db)).unwrap();
        let check = || loaded.confirm_source(Some(&project), Some(&db), None, None);
        check().unwrap();
        fs::write(&revision, manifest.replace("init", "fake")).unwrap();
        assert!(check().is_err());
        fs::write(&revision, &manifest).unwrap();
        check().unwrap();
        fs::create_dir(db.join("r1")).unwrap();
        fs::write(db.join("r1/manifest.json"), "{}").unwrap();
        assert!(check().is_err());
        fs::remove_file(db.join("r1/manifest.json")).unwrap();
        let rtl = dir.join("counter.v");
        let bytes = fs::read(&rtl).unwrap();
        fs::write(&rtl, vec![b' '; bytes.len()]).unwrap();
        assert!(check().is_err());
        fs::write(&rtl, bytes).unwrap();
        check().unwrap();
        let mut altered = loaded.inputs.project.clone();
        altered["note"] = "changed".into();
        fs::write(&project, altered.to_string()).unwrap();
        assert!(check().is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn actions_are_bound_to_one_loaded_snapshot() {
        let mut w = workspace();
        assert!(w.chat_ready(Some(&example()), None));
        assert!(!w.chat_ready(None, None));
        assert!(!w.chat_ready(Some(&example()), Some(Path::new("another"))));
        assert!(
            w.chat_action(Module::Floorplan, Summary)
                .unwrap()
                .contains("站点")
        );
        assert!(w.chat_action(Module::Synthesis, Summary).is_err());
        assert!(w.chat_action(Module::Timing, Critical).is_err());
        assert!(w.chat_action(Module::Routing, CheckSyntax).is_err());
        assert!(w.chat_finding(true).is_err());
        w.pending = Some(mpsc::channel().1);
        assert!(!w.chat_ready(Some(&example()), None));
        assert!(w.chat_action(Module::Rtl, Summary).is_err());
    }

    #[test]
    fn rtl_operations_target_the_unicode_draft_not_original_text() {
        let mut w = workspace();
        w.dirty = true;
        w.draft.rtl = "// 示例\r\n  module top;\nwire a;\nendmodule".into();
        let original = w.draft.rtl.clone();
        let run = |w: &mut Workspaces, a| w.chat_action(Module::Rtl, a);
        run(&mut w, CheckSyntax).unwrap();
        run(&mut w, JumpLine(2)).unwrap();
        let selected = |w: &Workspaces| {
            let (a, b) = w.form.outline.unwrap();
            w.draft.rtl.chars().skip(a).take(b - a).collect::<String>()
        };
        assert_eq!(selected(&w), "module");
        run(&mut w, Find("示例".into())).unwrap();
        assert_eq!(selected(&w), "示例");
        for unsupported in [
            JumpLine(0),
            JumpLine(5),
            Find("unknown".into()),
            Find("  ".into()),
        ] {
            assert!(run(&mut w, unsupported).is_err());
        }
        assert_eq!(selected(&w), "示例");
        assert_eq!(w.draft.rtl, original);
        w.draft.rtl = "// 模块\nmodule m; wire a\nendmodule".into();
        assert!(run(&mut w, CheckSyntax).unwrap_err().contains("第 3 行"));
        assert_eq!(selected(&w), "endmodule");
    }

    #[test]
    fn timing_switch_is_atomic_and_tracks_the_ui() {
        let mut w = workspace();
        w.db = Some("synthetic".into());
        let r = &mut w.loaded.as_mut().unwrap().results;
        r.timing = json!({"setup":{"wns_ns":1.2,"critical_path":[{"id":"pin:ff/D"}]}});
        let select = |temp| Timing {
            hold: Some(true),
            post_fill: Some(true),
            corner: Some(temp),
        };
        assert!(w.chat_action(Module::Timing, select(-40)).is_err());
        let corner = json!({"nominal_c":-40.0,"nominal_v":0.88,"hold":{
            "wns_ns":-0.00325,"violations":1,"startpoint":"pin:ff/Q","endpoint":"pin:ff/D",
            "critical_path":[{"id":"pin:ff/Q"},{"id":"pin:ff/D"}]}});
        w.loaded.as_mut().unwrap().results.postfill = Some(data::Postfill {
            root: PathBuf::new(),
            timing_pin: String::new(),
            delta_ff: 1.0,
            timing: json!({"corners":[corner,{"nominal_c":25},{"nominal_c":25}]}),
        });
        let msg = w.chat_action(Module::Timing, select(-40)).unwrap();
        assert!(msg.contains("-40 °C") && msg.contains("Hold WNS -3.25 ps"));
        assert_eq!(w.form.post_fill, Some(true));
        assert_eq!((w.form.corner, w.form.mode), (1, 1));
        w.chat_action(Module::Timing, Find("pin:ff/D".into()))
            .unwrap();
        assert_eq!(w.form.endpoint, "pin:ff/D");
        for temp in [25, 125] {
            assert!(w.chat_action(Module::Timing, select(temp)).is_err());
            assert_eq!(w.form.endpoint, "pin:ff/D");
            assert_eq!((w.form.corner, w.form.mode), (1, 1));
        }
        w.chat_action(Module::Timing, Critical).unwrap();
        assert!(w.form.endpoint.is_empty());
        let ctx = egui::Context::default();
        let frame = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                w.form
                    .timing(ui, &w.loaded.as_ref().unwrap().results, &mut None)
            });
        });
        assert!(
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="pin:ff/D"))
        );
        let pre = Timing {
            hold: Some(false),
            post_fill: Some(false),
            corner: None,
        };
        // The target has no matching corner. Do not fall back to its aggregate.
        assert!(w.chat_action(Module::Timing, pre.clone()).is_err());
        assert_eq!(
            (w.form.corner, w.form.mode, w.form.post_fill),
            (1, 1, Some(true))
        );
        w.form.corner = 0;
        let msg = w.chat_action(Module::Timing, pre).unwrap();
        assert!(msg.contains("Setup WNS 1.2000 ns"));
        assert_eq!((w.form.corner, w.form.mode), (0, 0));
        assert_eq!(w.form.post_fill, Some(false));
    }

    fn timing_workspace() -> Workspaces {
        let mut w = workspace();
        w.db = Some("synthetic".into());
        let r = &mut w.loaded.as_mut().unwrap().results;
        let row = |name: &str, temp: i64, v: f64, setup: f64, hold: f64| {
            let check = |wns: f64| {
                json!({"wns_ns":wns, "endpoints":2,
                "violations":usize::from(wns < 0.), "critical_path":[{"id":"pin:ff/D"}]})
            };
            json!({"corner":name,"nominal_c":temp,"nominal_v":v,"period_ns":2.0,
                "status":if setup < 0. || hold < 0. {"FAIL"} else {"PASS"},
                "library_sha256":name,"setup":check(setup),"hold":check(hold)})
        };
        r.timing = json!({"corner":"multi",
            "setup":{"wns_ns":0.1,"corner":"slow"},"hold":{"wns_ns":-0.00325,"corner":"fast"},
            "corners":[row("fast",-40,0.88,0.9,-0.00325),row("slow",125,0.72,0.1,0.005)]});
        r.postfill = Some(data::Postfill {
            root: PathBuf::new(),
            timing_pin: String::new(),
            delta_ff: 1.0,
            timing: json!({"corner":"multi",
                "setup":{"wns_ns":-0.00000005,"corner":"fast"},"hold":{"wns_ns":-0.003,"corner":"slow"},
                "corners":[row("fast",-40,0.88,-0.00000005,0.00000005),row("slow",125,0.72,0.0005,-0.003)]}),
        });
        w
    }

    #[test]
    fn timing_chat_reveals_requested_section_in_a_short_view() {
        let mut w = timing_workspace();
        let ctx = egui::Context::default();
        let visible = |w: &mut Workspaces, label: &str| {
            let mut frame = || {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(580., 290.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                w.form
                                    .timing(ui, &w.loaded.as_ref().unwrap().results, &mut None)
                            });
                        });
                    },
                )
            };
            for _ in 0..35 {
                frame();
            }
            frame().shapes.iter().any(|s| {
                matches!(&s.shape,egui::Shape::Text(t)
                if t.galley.text()==label && s.clip_rect.contains(t.pos+t.galley.size()*0.5))
            })
        };
        assert!(visible(&mut w, "Hold WNS / ps"));
        assert!(visible(&mut w, "+0.25"));
        w.chat_action(
            Module::Timing,
            Timing {
                hold: Some(true),
                post_fill: Some(true),
                corner: Some(125),
            },
        )
        .unwrap();
        assert!(visible(&mut w, "路径分析"));
        w.chat_show_comparison(Some(true), None).unwrap();
        assert!(visible(&mut w, "填充前后对比"));
        assert_eq!(w.form.corner, 2);
    }

    #[test]
    fn timing_comparison_pairs_actual_corners_when_extrema_move() {
        let mut w = timing_workspace();
        let all = w.chat_compare_timing(None, None).unwrap();
        assert!(all.contains("-40 °C · 0.88 V"));
        assert!(all.contains("125 °C · 0.72 V"));
        assert!(!all.contains("slow") && !all.contains("fast"));
        assert!(all.contains("Setup WNS 0.9000 → -5.0000e-8 ns（-0.9000 ns）"));
        assert!(all.contains("Hold WNS -3.25 → 5.00e-5 ps（+3.25 ps）"));
        assert!(all.contains("Hold WNS 5.00 → -3.00 ps（-8.00 ps）· 违规 0 → 1"));
        assert!(all.contains("不能作为签核依据"));
        assert!(!all.contains("0.1000 → -5.0000e-8"));
        let summary = w.chat_action(Module::Timing, Summary).unwrap();
        assert!(summary.contains("Setup WNS -5.0000e-8 ns（-40 °C · 0.88 V）"));
        assert!(summary.contains("Hold WNS -3.00 ps（125 °C · 0.72 V）"));
        assert!(!summary.contains("slow") && !summary.contains("fast"));
        w.form.corner = 2;
        w.form.post_fill = Some(false);
        w.form.endpoint = "saved".into();
        w.dirty = true;
        let slow = w.chat_compare_timing(Some(true), None).unwrap();
        assert!(slow.contains("原工程") && slow.contains("125 °C") && slow.contains("Hold WNS"));
        assert!(!slow.contains("-40 °C") && !slow.contains("Setup"));
        let fast = w.chat_compare_timing(Some(false), Some(-40)).unwrap();
        assert!(fast.contains("-40 °C") && !fast.contains("125 °C") && !fast.contains("Hold"));
        assert_eq!(
            (w.form.corner, w.form.mode, w.form.post_fill),
            (2, 0, Some(false))
        );
        assert_eq!(w.form.endpoint, "saved");
    }

    #[test]
    fn timing_comparison_requires_bound_complete_evidence() {
        let mut empty = workspace();
        assert!(empty.chat_compare_timing(None, None).is_err());
        empty.db = Some("synthetic".into());
        assert!(empty.chat_compare_timing(None, None).is_err());
        let mut w = timing_workspace();
        assert!(w.chat_compare_timing(None, Some(25)).is_err());
        w.form.corner = 3;
        assert!(w.chat_compare_timing(None, None).is_err());
        assert!(w.chat_action(Module::Timing, Summary).is_err());
        w.form.corner = 0;
        w.loaded.as_mut().unwrap().results.postfill = None;
        assert!(
            w.chat_compare_timing(None, None)
                .unwrap_err()
                .contains("填充后")
        );
        w.loaded.as_mut().unwrap().results.postfill_error = Some("rejected".into());
        assert!(
            w.chat_compare_timing(None, None)
                .unwrap_err()
                .contains("校验")
        );
        w.pending = Some(mpsc::channel().1);
        assert!(
            w.chat_compare_timing(None, None)
                .unwrap_err()
                .contains("读取")
        );
    }

    #[test]
    fn timing_comparison_rejects_ambiguous_and_mismatched_corners() {
        let mut w = timing_workspace();
        let r = &mut w.loaded.as_mut().unwrap().results;
        r.timing["corners"][1]["nominal_c"] = json!(-40);
        r.postfill.as_mut().unwrap().timing["corners"][1]["nominal_c"] = json!(-40);
        assert!(
            w.chat_compare_timing(None, Some(-40))
                .unwrap_err()
                .contains("多个工况")
        );
        w.form.corner = 2;
        let selected = w.chat_compare_timing(None, None).unwrap();
        assert!(selected.contains("0.72 V") && !selected.contains("0.88 V"));
        let r = &mut w.loaded.as_mut().unwrap().results;
        r.timing["corners"][1]["nominal_v"] = json!(0.88);
        r.postfill.as_mut().unwrap().timing["corners"][1]["nominal_v"] = json!(0.88);
        assert!(
            w.chat_compare_timing(None, None)
                .unwrap()
                .contains("工况 2")
        );
        for (pointer, value) in [
            ("/corners/0/corner", json!("slow")),
            ("/corners/0/nominal_c", json!(25)),
            ("/corners/0/nominal_v", json!(0.84)),
            ("/corners/0/library_sha256", json!("other")),
            ("/corners/0/setup/endpoints", json!(1)),
            ("/corners/0/hold/wns_ns", Value::Null),
            ("/corners", json!([])),
        ] {
            let mut w = timing_workspace();
            let post = &mut w
                .loaded
                .as_mut()
                .unwrap()
                .results
                .postfill
                .as_mut()
                .unwrap()
                .timing;
            *post.pointer_mut(pointer).unwrap() = value;
            assert!(w.chat_compare_timing(None, None).is_err(), "{pointer}");
        }
    }

    #[test]
    fn evidence_boundary_worst_corner_must_be_a_unique_actual_minimum() {
        for (pointer, value) in [
            ("/setup/corner", Value::Null),
            ("/corners/0/corner", json!("slow")),
            ("/corners/1/setup/wns_ns", json!(-1.0)),
            ("/corners/1/setup/wns_ns", Value::Null),
            ("/corners", json!([])),
        ] {
            let mut w = timing_workspace();
            let post = &mut w
                .loaded
                .as_mut()
                .unwrap()
                .results
                .postfill
                .as_mut()
                .unwrap()
                .timing;
            *post.pointer_mut(pointer).unwrap() = value;
            if pointer == "/corners/1/setup/wns_ns" {
                post["corners"][1]["setup"]["violations"] = json!(1);
            }
            assert!(w.chat_action(Module::Timing, Summary).is_err(), "{pointer}");
        }
        // Equal minima in distinct corners remain valid.
        let mut w = timing_workspace();
        let post = &mut w
            .loaded
            .as_mut()
            .unwrap()
            .results
            .postfill
            .as_mut()
            .unwrap()
            .timing;
        post["corners"][1]["setup"] = post["corners"][0]["setup"].clone();
        assert!(w.chat_action(Module::Timing, Summary).is_ok());
    }

    #[test]
    fn evidence_boundary_compare_rejects_absent_or_inconsistent_counts() {
        for count in [Value::Null, json!("0"), json!(-1), json!(0), json!(3)] {
            let mut w = timing_workspace();
            let r = &mut w.loaded.as_mut().unwrap().results;
            r.timing["corners"][0]["hold"]["violations"] = count.clone();
            assert!(
                w.chat_show_comparison(Some(true), Some(-40)).is_err(),
                "{count}"
            );
            assert!(w.form.reveal.is_none());
        }
    }

    #[test]
    fn evidence_boundary_inconsistent_path_cannot_replace_the_selection() {
        for (field, bad) in [
            ("critical_path", json!([null])),
            ("critical_path", json!([{"id":" "} ])),
            ("endpoint", json!("pin:other/D")),
            ("startpoint", json!("pin:other/Q")),
            ("violations", json!(1)),
            ("wns_ns", json!(-0.02)),
        ] {
            let mut w = timing_workspace();
            w.form.corner = 2;
            w.form.endpoint = "preserve".into();
            let check = &mut w
                .loaded
                .as_mut()
                .unwrap()
                .results
                .postfill
                .as_mut()
                .unwrap()
                .timing["corners"][0]["hold"];
            check[field] = bad;
            let action = Timing {
                hold: Some(true),
                post_fill: Some(true),
                corner: Some(-40),
            };
            assert!(w.chat_action(Module::Timing, action).is_err(), "{field}");
            assert_eq!(w.form.corner, 2);
            assert_eq!(w.form.mode, 0);
            assert_eq!(w.form.endpoint, "preserve");
            assert!(w.form.reveal.is_none());
        }
    }

    #[test]
    fn evidence_boundary_temperature_comparison_reveals_requested_corner() {
        let mut w = timing_workspace();
        w.form.corner = 2;
        w.form.post_fill = Some(false);
        w.form.endpoint = "old".into();
        let result = w.chat_show_comparison(Some(true), Some(-40)).unwrap();
        assert!(result.contains("-40 °C") && !result.contains("125 °C"));
        assert_eq!(w.form.corner, 1);
        assert_eq!(w.form.post_fill, Some(false));
        assert!(w.form.endpoint.is_empty());
        let c = egui::Context::default();
        let out = c.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                w.form
                    .timing(ui, &w.loaded.as_ref().unwrap().results, &mut None);
            });
        });
        assert!(out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().contains("工况 1") && t.galley.text().contains("→"))));
    }

    #[test]
    fn single_corner_shows_only_known_conditions_and_preserves_tiny_violations() {
        let mut w = workspace();
        w.db = Some("synthetic".into());
        w.loaded.as_mut().unwrap().results.timing = json!({
            "corner":"internal_library_not_a_display_label","nominal_c":25.0,"nominal_v":null,
            "setup":{"wns_ns":2.300663829,"critical_path":[{"id":"pin:ff/D"}]},
            "hold":{"wns_ns":-1e-14,"violations":1,"critical_path":[{"id":"pin:ff/D"}]}
        });
        let summary = w.chat_action(Module::Timing, Summary).unwrap();
        assert!(summary.contains("共 1 个工况") && summary.contains("25 °C"));
        assert!(!summary.contains("internal_library") && !summary.contains("— V"));
        assert!(!summary.contains("综合最差值"));
        assert!(summary.contains("Setup WNS 2.3007 ns"));
        assert!(summary.contains("Hold WNS -1.00e-11 ps"));
        let path = w
            .chat_action(
                Module::Timing,
                Timing {
                    hold: Some(true),
                    post_fill: None,
                    corner: Some(25),
                },
            )
            .unwrap();
        assert!(path.contains("Hold WNS -1.00e-11 ps") && path.contains("违规 1 项"));
        w.loaded.as_mut().unwrap().results.timing["nominal_c"] = Value::Null;
        let unknown = w.chat_action(Module::Timing, Summary).unwrap();
        assert!(unknown.contains("单一工况") && !unknown.contains("°C"));
    }

    #[test]
    fn filters_match_the_visible_object_tables() {
        let mut w = workspace();
        w.db = Some("synthetic".into());
        let r = &mut w.loaded.as_mut().unwrap().results;
        r.revision = 3;
        r.synth = json!({"instances":[{"name":"inst","pins":{"D":"out"}}],"cts":{"groups":[{"drivers":["out"]}]}});
        r.nets.push(data::Net {
            name: "out".into(),
            ..Default::default()
        });
        r.cells.push(data::Cell {
            name: "out".into(),
            master: "REG".into(),
            orient: "R0".into(),
            role: "active".into(),
            row: 1,
            x: 0,
            y: 0,
            width: 2,
            height: 1,
        });
        w.form.row = Some(0);
        for m in [
            Module::Synthesis,
            Module::Placement,
            Module::Cts,
            Module::Routing,
        ] {
            assert!(
                w.chat_action(m, Find("OUT".into()))
                    .unwrap()
                    .contains("匹配 1 项")
            );
            assert!(
                w.chat_action(m, Find("none".into()))
                    .unwrap()
                    .contains("匹配 0 项")
            );
            assert!(w.chat_action(m, Find("x".repeat(181))).is_err());
        }
        assert_eq!(w.form.row, None);
    }

    #[test]
    fn probe_boundary_workspace_units_must_match_tech_before_navigation() {
        let mut w = workspace();
        w.db = Some("synthetic".into());
        let loaded = w.loaded.as_mut().unwrap();
        let units = loaded.inputs.tech["dbu_per_micron"].as_u64().unwrap();
        let r = &mut loaded.results;
        r.layout_pin = "a".repeat(64);
        r.receipts.push(("repair".into(),Ok(json!({"stage":"repair","findings":[{"net":"q","bbox_dbu":[1,2,3,4],"dbu_per_micron":units+1}]}))));
        r.latest_repair = Some(0);
        assert!(w.chat_finding(true).is_err());
        let finding = &mut w.loaded.as_mut().unwrap().results.receipts[0]
            .1
            .as_mut()
            .unwrap()["findings"][0];
        finding["dbu_per_micron"] = json!(units);
        assert!(matches!(w.chat_finding(true), Ok(Action::JumpLayout(_))));
        let finding = &mut w.loaded.as_mut().unwrap().results.receipts[0]
            .1
            .as_mut()
            .unwrap()["findings"][0];
        finding["bbox_dbu"] = json!([1, 2, 0, 4]);
        assert!(w.chat_finding(true).is_err());
    }

    #[test]
    fn verification_never_overstates_coverage_or_links_a_changed_draft() {
        let mut w = workspace();
        w.db = Some("synthetic".into());
        let loaded = w.loaded.as_mut().unwrap();
        let units = loaded.inputs.tech["dbu_per_micron"].as_u64().unwrap();
        let r = &mut loaded.results;
        r.layout_pin = "source".into();
        r.physical = json!({"drc":"PASS","checks_not_executed":7});
        r.receipts.push(("suite".into(),Ok(json!({"stage":"suite","status":"REVIEW_REQUIRED","review_reasons":["RULE_COVERAGE_UNCONFIRMED"]}))));
        r.receipts.push(("repair".into(),Ok(json!({"stage":"repair","findings":[{"net":"q","rtl_line":1,"bbox_dbu":[1,2,3,4],"dbu_per_micron":units}]}))));
        r.latest_repair = Some(1);
        let text = w.chat_action(Module::Verification, Summary).unwrap();
        assert!(
            text.contains("REVIEW_REQUIRED")
                && text.contains("覆盖待确认")
                && text.contains("7 项规则未执行")
        );
        assert!(matches!(w.chat_finding(false), Ok(Action::JumpRtl)));
        assert!(w.form.outline.is_some());
        let Ok(Action::JumpLayout(target)) = w.chat_finding(true) else {
            panic!()
        };
        let probe: Value = serde_json::from_str(&target).unwrap();
        assert_eq!(probe["layout_sha256"], "source");
        w.dirty = true;
        assert!(w.chat_finding(false).is_err());
        assert!(w.chat_finding(true).is_err());
    }
}
