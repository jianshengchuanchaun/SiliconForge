use super::*;
use serde_json::json;

#[test]
fn cross_probe_checks_source_and_units() {
    let pin = "a".repeat(64);
    let checked = "c".repeat(64);
    let mut target = json!({"layout_sha256":pin,"checked_sha256":checked,"top":"dut",
        "dbu_per_micron":1000,"bbox_dbu":[1,2,3,4],"label":"out"});
    for sha in [&pin, &checked] {
        let p = Probe::from_logic(&target, Some(sha), "dut", 0.001).unwrap();
        assert_eq!(p.bounds, [1, 2, 3, 4]);
        assert!(p.waiting());
    }
    assert!(Probe::from_logic(&target, Some(&pin), "child", 0.001).is_none());
    assert!(Probe::from_logic(&target, Some(&pin), "dut", 0.01).is_none());
    assert!(Probe::from_logic(&target, Some(&"b".repeat(64)), "dut", 0.001).is_none());
    target["bbox_dbu"] = json!([1, 40, 3, 2]);
    assert!(Probe::from_logic(&target, Some(&pin), "dut", 0.001).is_none());
}

fn status(rev: usize) -> Value {
    let entries:Vec<Value>=STEPS[..=rev].iter().enumerate().map(|(i,phase)|
        json!({"revision":i,"stage":phase,"actor":format!("agent{i}"),"head":format!("{i:064x}"),"parent":i.checked_sub(1).map(|p|format!("{p:064x}"))})).collect();
    let result = if rev == 5 { "PASS" } else { "NOT_RUN" };
    json!({
        "schema":"siliconforge.db-status.v1",
        "stage":STEPS[rev], "next":STEPS.get(rev+1),"top":"counter8","revision":rev,
        "head":entries.last().unwrap()["head"], "history": entries,
        "verification":{"drc":result,"drc_count":0,"lvs":result,"lvs_count":0,"erc":result,"erc_count":0},
        "release_allowed":false,
        "layout_sha256":(rev>=4).then(||"a".repeat(64)),
        "checked_sha256":(rev==5).then(||"b".repeat(64)),
        "summary":{"dbu_per_micron":1000,"counts":{"net":33,"inst":31}}
    })
}

fn linked(s: &Value) -> Value {
    json!({
        "schema":"siliconforge.object.v1", "id":"net:clk","head":s["head"],"revision":s["revision"],
        "top":s["top"],"dbu_per_micron":1000,"links":["pin:u_dff_0/CLK","port:clk"],"link_count":2
    })
}

#[test]
fn reject_broken_chain_and_accidental_pass() {
    for n in 0..=5 {
        validate(&status(n)).unwrap();
    }
    let mut a = status(3);
    a["verification"]["drc"] = "PASS".into();
    assert!(validate(&a).is_err());
    for (key, v) in [
        ("head", json!("f".repeat(64))),
        ("stage", json!("stream")),
        ("history", json!([])),
        ("release_allowed", json!(true)),
        ("checked_sha256", Value::Null),
    ] {
        let mut s = status(5);
        s[key] = v;
        assert!(validate(&s).is_err(), "{key}");
    }
    let mut s = status(5);
    s["verification"]["drc_count"] = 12.into();
    assert!(validate(&s).is_err());
    s["verification"]["drc"] = "FAIL".into();
    validate(&s).unwrap();
}

#[test]
fn trial_history_requires_exact_layout_and_head() {
    let s = status(5);
    let mut b = Binding {
        path: "db".into(),
        layout: "b".repeat(64),
        head: Some(s["head"].as_str().unwrap().into()),
    };
    assert!(b.matches(&s));
    b.head = Some("0".repeat(64));
    assert!(!b.matches(&s));
    b.head = None;
    assert!(!b.matches(&s));
    b.layout = "a".repeat(64);
    assert!(b.matches(&s));
}

#[test]
fn timed_db_uses_an_extra_phase_before_physical_checks() {
    let mut s = status(4);
    s["timing_enabled"] = json!(true);
    s["next"] = json!("sta");
    validate(&s).unwrap();
    let report =
        json!({"wns_ns":0.15,"tns_ns":0.0,"violations":0,"endpoints":8,"endpoint":"port:y7"});
    s["timing"] = json!({
        "schema":"siliconforge.sta.v1","status":"PASS","estimated":true,"release_allowed":false,"period_ns":2.,
        "binding":{"stage":"pre_fill_routing","stream_head":s["head"],"layout_sha256":s["layout_sha256"]},
        "clamped_lookups":0,"max_cap_violations":0,"max_slew_violations":0,"setup":report,"hold":report
    });
    assert!(validate(&s).is_err());
    for (n, stage) in [(5, "sta"), (6, "verify")] {
        let item = json!({"stage":stage,"revision":n,"head":format!("{n:064x}"),"parent":s["head"],"actor":"test"});
        s["head"] = item["head"].clone();
        s["revision"] = json!(n);
        s["stage"] = json!(stage);
        s["history"].as_array_mut().unwrap().push(item);
        if n == 5 {
            s["next"] = json!("verify")
        } else {
            s["next"] = Value::Null;
            s["verification"] = status(5)["verification"].clone();
            s["checked_sha256"] = json!("e".repeat(64));
        }
        validate(&s).unwrap();
    }
    s["timing"]["max_slew_violations"] = json!(3);
    assert!(validate(&s).is_err());
    s["timing"]["status"] = json!("INCONCLUSIVE");
    validate(&s).unwrap();
    s["timing"]["binding"]["stream_head"] = json!("b".repeat(64));
    assert!(validate(&s).is_err());
}

#[test]
#[ignore = "requires a sibling CLI and SF_VIEWER_TIMED pointing at a timed database"]
fn read_timed_database() {
    let root = PathBuf::from(std::env::var_os("SF_VIEWER_TIMED").unwrap());
    let mut panel = Panel {
        root: Some(root.clone()),
        ..Panel::default()
    };
    for id in ["timing:setup", "timing:hold"] {
        let snapshot = read(&root, Some(id), None).unwrap();
        let path = snapshot.object.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(path["kind"], "timing");
        assert!(path["links"].as_array().unwrap().len() >= 2);
        panel.snapshot = Some(snapshot);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(
                    ui,
                    Canvas {
                        sha: None,
                        cell: "",
                        um: 0.001,
                        markers: false,
                    },
                );
            });
        });
    }
}

#[test]
fn object_must_match_expected_head_and_request() {
    let s = status(5);
    let v = linked(&s);
    check_object(&s, "net:clk", v.clone()).unwrap();
    assert!(check_object(&status(4), "net:clk", v.clone()).is_err());
    assert!(check_object(&s, "inst:u_d0", v.clone()).is_err());
    for (k, bad) in [
        ("links", json!([42])),
        ("links", json!(["bad\nline"])),
        ("link_count", json!(1)),
        ("top", json!("another_design")),
    ] {
        let mut x = v.clone();
        x[k] = bad;
        assert!(check_object(&s, "net:clk", x).is_err(), "{k}");
    }
}

#[test]
fn probe_requires_bound_layout_and_matching_units() {
    let s = status(5);
    let raw = "a".repeat(64);
    let checked = "b".repeat(64);
    let mut c = Canvas {
        sha: Some(&raw),
        cell: "counter8",
        um: 0.001,
        markers: false,
    };
    c.binding(&s).unwrap();
    c.sha = Some(&checked);
    assert!(c.binding(&s).unwrap().contains("pre-fill"));
    c.um = 0.0005;
    assert!(c.binding(&s).is_err());
    c.um = 0.001;
    c.cell = "wrong";
    assert!(c.binding(&s).is_err());
    c.cell = "counter8";
    c.markers = true;
    assert!(c.binding(&s).is_err());
    c.markers = false;
    assert!(c.binding(&status(4)).is_err());
    c.sha = None;
    assert!(c.binding(&s).is_err());
}

#[test]
fn point_and_box_navigation_are_one_shot() {
    assert_eq!(bounds(&json!({"at":[11,20]})), Some([11, 20, 11, 20]));
    assert!(bounds(&json!({"bbox":[10,0,1,1]})).is_none());
    assert!(bounds(&json!({"at":[0.1,10]})).is_none());
    let mut p = Probe {
        id: "inst:u_d0".to_owned(),
        path: None,
        bounds: bounds(&json!({"bbox":[8,10,28,40]})).unwrap(),
        um: 0.001,
        stage: ProbeStage::Waiting,
    };
    let viewport = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 480.));
    let mut camera = Camera::default();
    p.focus(viewport, &mut camera);
    assert_eq!(camera.center, [18., 25.]);
    camera.center = [11., 12.];
    p.focus(viewport, &mut camera);
    assert_eq!(camera.center, [11., 12.]);
}

#[test]
fn render_history_links_and_early_stage_in_backend() {
    let mut app = crate::App::demo();
    let ctx = egui::Context::default();
    app.digital.page = super::super::Page::Database;
    app.digital.open = true;
    for rev in [0, 1, 4, 5] {
        let s = status(rev);
        app.digital.database = Panel {
            root: Some(PathBuf::from("example/db")),
            snapshot: Some(Snapshot {
                object: (rev > 0).then(|| Ok(linked(&s))),
                status: s,
            }),
            ..Panel::default()
        };
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.digital_window(ctx));
    }
}

#[test]
#[ignore = "requires sibling CLI and SF_VIEWER_DB pointing at a compiled counter database"]
fn read_local_counter_database() {
    let path = PathBuf::from(std::env::var_os("SF_VIEWER_DB").unwrap());
    let s = read(&path, Some("net:clk"), None).unwrap();
    assert!(s.object.unwrap().unwrap()["link_count"].as_u64().unwrap() > 0);
    let p = read(&path, Some("inst:u_d0"), Some(&s.status["head"])).unwrap();
    assert!(bounds(&p.object.unwrap().unwrap()).is_some());
}

#[test]
fn probe_boundary_logic_requires_real_hash_and_single_line_label() {
    let pin = "b".repeat(64);
    let check = |hash: &str, label: &str| {
        let issue = json!({"layout_sha256":hash,"top":"dut","label":label,
            "bbox_dbu":[-1,-2,3,4],"dbu_per_micron":2000});
        Probe::from_logic(&issue, Some(hash), "dut", 0.0005)
    };
    assert!(check(&pin, "valid").is_some());
    assert!(check(&"x".repeat(64), "valid").is_none());
    for bad in ["", "  ", "p1\np2", "p1\tp2"] {
        assert!(check(&pin, bad).is_none());
    }
}

#[test]
fn probe_boundary_database_rejects_overflow_and_malformed_point() {
    for obj in [
        json!({"at":[i64::MAX,0]}),
        json!({"bbox":[i64::MIN,-1,2,3]}),
        json!({"at":[0],"bbox":[0,1,2,3]}),
        json!({"at":[1.5,1]}),
        json!({"bbox":[0,3,1,2]}),
    ] {
        assert!(bounds(&obj).is_none(), "{obj}");
    }
    assert_eq!(bounds(&json!({"at":[-9,3]})), Some([-9, 3, -9, 3]));
}

#[test]
fn probe_boundary_wait_for_real_viewport_and_preserve_integer_center() {
    let mut p = Probe {
        id: "via".into(),
        path: None,
        bounds: [i32::MIN as i64, -5, i32::MAX as i64, 4],
        um: 0.0005,
        stage: ProbeStage::Waiting,
    };
    let mut camera = Camera::default();
    for hidden in [Rect::ZERO, Rect::NOTHING, Rect::EVERYTHING] {
        p.focus(hidden, &mut camera);
        assert!(p.waiting());
        assert_eq!(camera.center, [0., 0.]);
        assert_eq!(camera.zoom, 1.);
    }
    let view = Rect::from_min_size(egui::pos2(140., 45.), egui::vec2(372., 235.));
    p.focus(view, &mut camera);
    assert!(!p.waiting());
    assert_eq!(camera.center, [-0.5, -0.5]);
    assert!(camera.zoom > 0. && camera.zoom.is_finite());
    for point in [[f64::from(i32::MIN), -5.], [f64::from(i32::MAX), 4.]] {
        assert!(view.contains(camera.screen(view, point)));
    }
}

#[test]
fn probe_boundary_render_has_backing_and_elides_long_labels_in_both_themes() {
    let ctx = egui::Context::default();
    let mut probe = Probe {
        id: "pin:".to_owned() + &"long_label/".repeat(40),
        path: None,
        bounds: [-8, -4, 8, 4],
        um: 0.001,
        stage: ProbeStage::Waiting,
    };
    let mut camera = Camera::default();
    for dark in [false, true] {
        ctx.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        for dpi in [1., 1.5, 2.] {
            ctx.set_pixels_per_point(dpi);
            let view = Rect::from_min_size(egui::pos2(100., 35.), egui::vec2(258., 150.));
            let expected = if dark {
                Color32::WHITE
            } else {
                crate::theme::SHELL_PINK
            };
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(940., 600.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    let p = ctx
                        .layer_painter(egui::LayerId::background())
                        .with_clip_rect(view);
                    probe.focus(view, &mut camera);
                    probe.paint(&p, view, camera);
                },
            );
            assert!(probe.visible());
            let mut backing = false;
            let mut ink = false;
            let mut label = false;
            for item in &out.shapes {
                match &item.shape {
                    egui::Shape::Rect(r) if r.stroke.width == 5. => {
                        backing = r.stroke.color == Color32::from_rgb(32, 33, 36);
                    }
                    egui::Shape::Rect(r) if r.stroke.width == 2. => {
                        ink = r.stroke.color == expected;
                    }
                    egui::Shape::Text(t) => {
                        label = t.galley.elided
                            && view.contains_rect(Rect::from_min_size(t.pos, t.galley.size()));
                    }
                    _ => {}
                }
            }
            assert!(
                backing && ink && label,
                "dark {dark}, dpi {dpi}: {backing}/{ink}/{label}"
            );
        }
    }
}

#[test]
fn probe_boundary_exterior_drc_marker_and_offscreen_transition() {
    let a = i64::from(i32::MAX) + 30;
    let target = json!({"kind":"violation","bbox":[a,-120,a+7,-100]});
    let mut probe = Probe {
        id: "violation:3".into(),
        path: None,
        bounds: bounds(&target).unwrap(),
        um: 0.0005,
        stage: ProbeStage::Waiting,
    };
    let ctx = egui::Context::default();
    let view = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(640., 440.));
    let mut camera = Camera::default();
    let _ = ctx.run(Default::default(), |ctx| {
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(view);
        probe.focus(view, &mut camera);
        assert_eq!(camera.center, [a as f64 + 3.5, -110.]);
        probe.paint(&painter, view, camera);
        assert!(probe.visible());
        camera.pan(egui::vec2(2800., 0.));
        probe.paint(&painter, view, camera);
        assert!(!probe.visible());
        probe.focus(view, &mut camera);
        assert_ne!(camera.center, [a as f64 + 3.5, -110.]);
    });
}
