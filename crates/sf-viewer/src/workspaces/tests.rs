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
