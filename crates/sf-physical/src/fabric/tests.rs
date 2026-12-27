use super::*;
use std::{
    env,
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let tag = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // Windows wall-clock timestamps may be identical across parallel tests.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("sf-fabric-{}-{tag}-{seq}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // Only this test's exclusively-created scratch folder.
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/project.json")
}

fn check_pipeline(project: &Path, golden: Option<&Path>) {
    let tmp = Scratch::new();
    let mut state = None;
    for phase in ["synth", "place", "route", "stream"] {
        let dir = tmp.0.join(phase);
        let value = stage(project, phase, state.as_ref(), &dir).unwrap();
        assert!(dir.is_dir());
        assert_eq!(value["phase"], phase);
        assert_eq!(value["synth"]["verification"]["status"], "PASS");
        assert_eq!(value["build"].is_null(), phase == "synth");
        if phase != "synth" {
            let build = &value["build"];
            assert_eq!(build["stage"], phase);
            assert_eq!(build["layout_sha256"].is_null(), phase != "stream");
            assert_eq!(
                build["wires"].as_array().unwrap().is_empty(),
                phase == "place"
            );
            assert_eq!(
                build["labels"].as_array().unwrap().is_empty(),
                phase == "place"
            );
            assert_eq!(
                build["pin_access"].as_array().unwrap().len(),
                value["synth"]["instances"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|g| g["pins"].as_object().unwrap().len())
                    .sum::<usize>()
            );
            assert_eq!(build["release_allowed"], false);
            if phase == "stream" {
                assert_eq!(
                    build["layout_sha256"],
                    digest(&fs::read(dir.join("layout.gds")).unwrap())
                );
            }
        }
        if let Some(last) = &state {
            assert_eq!(last["synth"], value["synth"]);
            if phase == "route" || phase == "stream" {
                for key in ["instances", "pin_access", "die"] {
                    assert_eq!(last["build"][key], value["build"][key]);
                }
            }
            if phase == "stream" {
                for key in ["wires", "labels"] {
                    assert_eq!(last["build"][key], value["build"][key]);
                }
            }
        }
        // Emulate a new process reading the serialized database checkpoint.
        state = Some(json_input::<Value>(&serde_json::to_vec(&value).unwrap()).unwrap());
    }
    let direct = tmp.0.join("direct");
    let report = compile(project, &direct).unwrap();
    for file in [
        "layout.gds",
        "build.json",
        "mapped.v",
        "result.json",
        "synth.json",
    ] {
        let out = fs::read(tmp.0.join("stream").join(file)).unwrap();
        assert!(
            out == fs::read(direct.join(file)).unwrap(),
            "different {file}"
        );
        if let Some(prior) = golden {
            let prior = fs::read(prior.join(file)).unwrap();
            if file == "synth.json" {
                let mut json: Value = json_input(&prior).unwrap();
                json["tool_version"] = env!("CARGO_PKG_VERSION").into();
                assert_eq!(json, json_input::<Value>(&out).unwrap());
            } else {
                assert!(out == prior, "prior {file} differs");
            }
        }
    }
    eprintln!(
        "Retained layout {} for {} gates",
        report["layout_sha256"], report["counts"]["active"]
    );
}

#[test]
fn persistent_pipeline_matches_compile() {
    check_pipeline(&example(), None);
    // Optional, operator-owned regression against a previous release.
    if let Some(project) = env::var_os("SF_REGRESSION_COUNTER_PROJECT") {
        let baseline =
            env::var_os("SF_REGRESSION_COUNTER_BUILD").expect("Expected baseline build directory");
        check_pipeline(Path::new(&project), Some(Path::new(&baseline)));
    }
}

#[test]
fn refuses_wrong_order_or_mutated_checkpoint() {
    let tmp = Scratch::new();
    let p = example();
    let first = tmp.0.join("synth");
    let rejected = tmp.0.join("bad");
    let s = stage(&p, "synth", None, &first).unwrap();
    assert!(stage(&p, "synth", None, &first).is_err());
    assert!(stage(&p, "route", Some(&s), &rejected).is_err());
    assert!(stage(&p, "stream", None, &rejected).is_err());
    assert!(stage(&p, "other", Some(&s), &rejected).is_err());
    let mut changed = s.clone();
    changed["synth"]["instances"][0]["name"] = "renamed".into();
    assert!(stage(&p, "place", Some(&changed), &rejected).is_err());
    let mut placed = stage(&p, "place", Some(&s), &tmp.0.join("placed")).unwrap();
    let mut routed = stage(&p, "route", Some(&placed), &tmp.0.join("routed")).unwrap();
    placed["build"]["pin_access"][0]["at"][0] = 0.into();
    assert!(stage(&p, "route", Some(&placed), &rejected).is_err());
    routed["build"]["wires"][0]["rect"][0] = 0.into();
    assert!(stage(&p, "stream", Some(&routed), &rejected).is_err());
    assert!(!rejected.exists());
}

#[test]
fn refuses_project_or_library_drift() {
    let tmp = Scratch::new();
    let base = example();
    let project = tmp.0.join("project.json");
    fs::copy(&base, &project).unwrap();
    let raw = fs::read(&base).unwrap();
    let p: Project = json_input(&raw).unwrap();
    for f in p.sha256.keys() {
        fs::copy(base.parent().unwrap().join(f), tmp.0.join(f)).unwrap();
    }
    let s = stage(&project, "synth", None, &tmp.0.join("synth")).unwrap();
    let rejected = tmp.0.join("bad");
    fs::write(&project, [raw.as_slice(), b" "].concat()).unwrap();
    assert!(stage(&project, "place", Some(&s), &rejected).is_err());
    fs::write(&project, raw).unwrap();
    fs::write(tmp.0.join(p.library), b"changed").unwrap();
    assert!(stage(&project, "place", Some(&s), &rejected).is_err());
    assert!(!rejected.exists());
}

#[test]
fn periodic_columns_have_separate_body_buses_and_power_stripes() {
    let tmp = Scratch::new();
    let base = example();
    let mut p: Value = json_input(&fs::read(&base).unwrap()).unwrap();
    for f in ["rtl", "map", "library"] {
        let name = p[f].as_str().unwrap();
        fs::copy(base.parent().unwrap().join(name), tmp.0.join(name)).unwrap();
    }
    let mut tech: Value = json_input(&fs::read(base.with_file_name("tech.json")).unwrap()).unwrap();
    p["schema"] = json!("siliconforge.rtl-project.v1");
    tech["local_ports"] = json!(true);
    tech["tap_pitch_sites"] = json!(64);
    tech["row_sites"] = json!(196);
    let bytes = serde_json::to_vec(&tech).unwrap();
    p["sha256"]["tech.json"] = json!(digest(&bytes));
    fs::write(tmp.0.join("tech.json"), bytes).unwrap();
    let project = tmp.0.join("project.json");
    fs::write(&project, serde_json::to_vec(&p).unwrap()).unwrap();
    check_pipeline(&project, None);
    let out = tmp.0.join("periodic");
    let report = compile(&project, &out).unwrap();
    assert_eq!(report["counts"]["tap"], 12);
    assert_eq!(report["geometry"]["stripe"], 8);
    assert_eq!(report["geometry"]["body"], 8);
    #[derive(Deserialize)]
    struct Export {
        instances: Vec<Instance>,
        wires: Vec<Wire>,
        labels: Vec<Label>,
    }
    let layout: Export = json_input(&fs::read(out.join("build.json")).unwrap()).unwrap();
    for row in 0..4 {
        let mut x: Vec<_> = layout
            .instances
            .iter()
            .filter(|i| i.role == "tap" && i.row == row)
            .map(|i| i.x)
            .collect();
        x.sort_unstable();
        assert_eq!(x, vec![2880, 18240, 33600]);
    }
    for net in ["BIAS_A", "BIAS_B"] {
        let cuts = layout
            .wires
            .iter()
            .filter(|w| w.kind == "via" && w.net == net && w.layer == [45, 0])
            .count();
        assert_eq!(cuts, 3);
        assert_eq!(layout.labels.iter().filter(|l| l.text == net).count(), 1);
    }
}

#[test]
fn local_stubs_reduce_wire_span_without_changing_placement() {
    let base = example();
    let synth = crate::synthesis::synthesize(
        &base.with_file_name("counter.v"),
        &base.with_file_name("map.json"),
    )
    .unwrap();
    let c: Circuit = serde_json::from_value(synth).unwrap();
    let mut t: Tech = json_input(&fs::read(base.with_file_name("tech.json")).unwrap()).unwrap();
    let measure = |t: &Tech| {
        let mut layout = Layout::default();
        layout.place(t, &c).unwrap();
        layout.route(t, &c).unwrap();
        let mut span = 0;
        for w in &layout.wires {
            if matches!(w.kind.as_str(), "trunk" | "escape") {
                span += (w.rect[2] - w.rect[0]).max(w.rect[3] - w.rect[1]);
            }
        }
        (span, layout.pin_access)
    };
    let (baseline, pins) = measure(&t);
    t.local_ports = true;
    let (shorter, new_pins) = measure(&t);
    assert!(shorter < baseline);
    assert!(pins == new_pins);
}

#[test]
fn global_guides_match_the_persisted_placement_and_detailed_routes() {
    let tmp = Scratch::new();
    let base = example();
    let mut p: Value = json_input(&fs::read(&base).unwrap()).unwrap();
    for f in ["rtl", "map", "library"] {
        let n = p[f].as_str().unwrap();
        fs::copy(base.parent().unwrap().join(n), tmp.0.join(n)).unwrap();
    }
    let mut tech: Value = json_input(&fs::read(base.with_file_name("tech.json")).unwrap()).unwrap();
    tech["global_route"] = json!(true);
    tech["refine_placement"] = json!(true);
    tech["channel_margin"] = json!(4096);
    tech["channel_limit"] = json!(128);
    tech["local_ports"] = json!(true);
    let bytes = serde_json::to_vec(&tech).unwrap();
    p["sha256"]["tech.json"] = json!(digest(&bytes));
    fs::write(tmp.0.join("tech.json"), bytes).unwrap();
    let project = tmp.0.join("project.json");
    fs::write(&project, serde_json::to_vec(&p).unwrap()).unwrap();
    check_pipeline(&project, None);
    let s = stage(&project, "synth", None, &tmp.0.join("s")).unwrap();
    let mut place = stage(&project, "place", Some(&s), &tmp.0.join("p")).unwrap();
    let q = stage(&project, "route", Some(&place), &tmp.0.join("r")).unwrap();
    let b = &q["build"];
    let g = &b["global_route"];
    assert_eq!(g, &place["build"]["global_route"]);
    assert!(g["hpwl_dbu"].as_u64().unwrap() <= g["baseline_hpwl_dbu"].as_u64().unwrap());
    assert!(g["peak_demand"].as_u64().unwrap() <= g["capacity"].as_u64().unwrap());
    assert!(g["capacity"].as_u64().unwrap() < b["signals"].as_u64().unwrap());
    assert_eq!(g["overflow"], 0);
    assert_eq!(
        g["demand_bins"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_u64)
            .max(),
        g["peak_demand"].as_u64()
    );
    assert!(g["hpwl_dbu"].as_u64().unwrap() <= g["pre_refine_hpwl_dbu"].as_u64().unwrap());
    assert_eq!(g["channel_margin"], 4096);
    assert_eq!(g["channel_limit"], 128);
    for w in b["wires"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["kind"] == "trunk")
    {
        let a = w["rect"][1].as_i64().unwrap();
        let z = w["rect"][3].as_i64().unwrap();
        assert_eq!(g["channels"][w["net"].as_str().unwrap()], (a + z) / 2);
    }
    place["build"]["global_route"]["channels"]["extra"] = json!(1);
    assert!(stage(&project, "route", Some(&place), &tmp.0.join("invalid")).is_err());
}

#[test]
fn global_capacity_is_enforced_before_routing() {
    let base = example();
    let synth = crate::synthesis::synthesize(
        &base.with_file_name("counter.v"),
        &base.with_file_name("map.json"),
    )
    .unwrap();
    let c: Circuit = serde_json::from_value(synth).unwrap();
    let mut t: Tech = json_input(&fs::read(base.with_file_name("tech.json")).unwrap()).unwrap();
    t.channel_limit = Some(1);
    assert!(t.validate(&c).is_err());
    t.global_route = true;
    t.channel_margin = -1;
    assert!(t.validate(&c).is_err());
    t.channel_margin = 0;
    t.validate(&c).unwrap();
    let mut l = Layout::default();
    assert!(
        l.place(&t, &c)
            .unwrap_err()
            .contains("Global channel overflow")
    );
    assert!(l.instances.is_empty() && l.wires.is_empty());
    t.channel_limit = None;
    l.place(&t, &c).unwrap();
    let mut guide = serde_json::to_value(l.global_route.as_ref().unwrap()).unwrap();
    guide["channels"]["bad_signal"] = json!(999);
    let changed: global::Plan = serde_json::from_value(guide).unwrap();
    assert!(changed.check(&t, &c, &l).is_err());
}

fn panel_fixture() -> (Circuit, Tech) {
    let base = example();
    let synth = crate::synthesis::synthesize(
        &base.with_file_name("counter.v"),
        &base.with_file_name("map.json"),
    )
    .unwrap();
    let c: Circuit = serde_json::from_value(synth).unwrap();
    let mut t: Tech = json_input(&fs::read(base.with_file_name("tech.json")).unwrap()).unwrap();
    t.rows = 16;
    t.panel_rows = Some(4);
    t.panel_heights = vec![4, 6, 6];
    t.global_route = true;
    t.local_ports = true;
    t.center_ports = true;
    (c, t)
}

#[test]
fn regional_weights_need_a_timing_pass_and_a_bound_net() {
    let (c, mut t) = panel_fixture();
    t.weighted_regions = true;
    t.timing_sweeps = 2;
    assert!(t.validate(&c).is_err());
    t.region_sweeps = 2;
    assert!(t.validate(&c).is_err());
    let g = c.instances.iter().find(|g| g.kind == "DFF").unwrap();
    t.drive_outputs = serde_json::from_value(json!({"DFF":"Q"})).unwrap();
    t.net_weights.insert(g.pins["Q"].clone(), 5);
    t.validate(&c).unwrap();
    t.region_nets = vec!["missing".to_owned()];
    assert!(t.validate(&c).is_err());
    t.region_nets = vec![g.pins["Q"].clone(); 2];
    assert!(t.validate(&c).is_err());
    t.region_nets.pop();
    t.weighted_regions = false;
    assert!(t.validate(&c).is_err());
    t.weighted_regions = true;
    t.validate(&c).unwrap();
    let mut a = panel::register_order(&c, false, false);
    let mut b = a.clone();
    panel::relax_regions(&t, &c, &mut a);
    panel::relax_regions(&t, &c, &mut b);
    assert_eq!(a, b);
    a.sort_unstable();
    assert_eq!(a, (0..c.instances.len()).collect::<Vec<_>>());
}

#[test]
fn weighted_driver_requires_timing_and_a_unique_bound_output() {
    let (mut c, mut t) = panel_fixture();
    let idx = c.instances.iter().position(|g| g.kind == "DFF").unwrap();
    let net = c.instances[idx].pins["Q"].clone();
    assert!(t.net_weights.is_empty());
    t.net_weights.insert(net.clone(), 3);
    assert!(t.validate(&c).is_err());
    t.timing_sweeps = 2;
    assert!(t.validate(&c).is_err());
    t.drive_outputs = serde_json::from_value(json!({"DFF":"Q"})).unwrap();
    t.validate(&c).unwrap();
    let mut layout = Layout::default();
    layout.place(&t, &c).unwrap();
    assert!(
        layout
            .instances
            .iter()
            .any(|g| g.name == c.instances[idx].name)
    );
    t.net_weights.insert("not_a_net".into(), 1);
    assert!(t.validate(&c).is_err());
    t.net_weights.remove("not_a_net");
    for bad in [0, 33] {
        t.net_weights.insert(net.clone(), bad);
        assert!(t.validate(&c).is_err());
    }
    t.net_weights.insert(net.clone(), 3);
    let other = c
        .instances
        .iter_mut()
        .enumerate()
        .find(|(i, g)| *i != idx && g.kind == "DFF")
        .unwrap()
        .1;
    other.pins.insert("Q".into(), net);
    assert!(t.validate(&c).is_err());
}

#[test]
fn region_relaxation_requires_panels_and_preserves_legal_escape() {
    let (c, mut t) = panel_fixture();
    assert_eq!(t.region_sweeps, 0);
    let identity = (0..c.instances.len()).collect::<Vec<_>>();
    let mut order = identity.clone();
    panel::relax_regions(&t, &c, &mut order);
    assert_eq!(order, identity);
    t.region_sweeps = 17;
    assert!(t.validate(&c).is_err());
    t.region_sweeps = 3;
    assert_eq!(t.stretch_weight, 0);
    assert_eq!(t.clock_weight, 0);
    t.clock_weight = 1;
    assert!(t.validate(&c).is_err());
    t.clock_weight = 0;
    t.stretch_weight = 2;
    assert!(t.validate(&c).is_err());
    t.timing_sweeps = 16;
    t.stretch_weight = 9;
    assert!(t.validate(&c).is_err());
    t.stretch_weight = 2;
    t.clock_weight = 33;
    assert!(t.validate(&c).is_err());
    t.clock_weight = 3;
    t.validate(&c).unwrap();
    panel::relax_regions(&t, &c, &mut order);
    let mut replay = identity.clone();
    panel::relax_regions(&t, &c, &mut replay);
    assert_eq!(order, replay);
    order.sort_unstable();
    assert_eq!(order, identity);
    let mut layout = Layout::default();
    layout.place(&t, &c).unwrap();
    let (lo, hi) = layout.route(&t, &c).unwrap();
    layout.power(&t, lo, hi).unwrap();
    layout
        .finish_route(&t, layout.global_route.as_ref().unwrap().die(&t))
        .unwrap();
    t.panel_rows = None;
    t.panel_heights.clear();
    t.timing_sweeps = 0;
    t.stretch_weight = 0;
    t.clock_weight = 0;
    assert!(t.validate(&c).is_err());
}

#[test]
fn remote_load_cluster_uses_same_band_for_masks_pressure_and_route() {
    let (mut c, mut t) = panel_fixture();
    c.ports.clear();
    let net = "sf_src_a".to_owned();
    c.instances = (0..9)
        .map(|i| Gate {
            name: format!("g{i}"),
            kind: "INV".into(),
            master: "INV_X1".into(),
            pins: if matches!(i, 0 | 6..=8) {
                BTreeMap::from([(if i == 0 { "Z" } else { "A" }.to_owned(), net.clone())])
            } else {
                BTreeMap::new()
            },
        })
        .collect();
    let order: Vec<_> = (0..9).collect();
    let pins = [0, 10, 11, 12]
        .into_iter()
        .enumerate()
        .map(|(i, row)| PinAccess {
            instance: format!("g{i}"),
            pin: "A".into(),
            net: net.clone(),
            layer: t.metals[0],
            at: [0, t.y(row) + t.height / 2],
            column: t.origin[0] + (i as i64 + 1) * t.site,
        })
        .collect::<Vec<_>>();
    for (sweeps, mask, expected, row_lo, row_hi) in [
        (0, 0b011, vec![0, 1, 0], 4, 10),
        (3, 0b111, vec![0, 0, 1], 10, 16),
    ] {
        t.region_sweeps = sweeps;
        let reserve = panel::Reservation::new(&t, &c, &order);
        assert_eq!(reserve.mask(&net, 0), mask);
        assert_eq!(panel::pressure(&t, &c, &pins), expected);
        let mut tracks = panel::Tracks::default();
        let y = tracks
            .assign(
                &t,
                &pins.iter().collect::<Vec<_>>(),
                0,
                10 * t.site,
                t.track,
            )
            .unwrap();
        assert!(y > t.y(row_lo) && y < t.y(row_hi));
    }
}

#[test]
fn panel_tracks_preserve_binding_and_support_both_orderings() {
    let (c, mut t) = panel_fixture();
    for registers in [false, true] {
        t.register_panels = registers;
        t.validate(&c).unwrap();
        let mut layout = Layout::default();
        layout.place(&t, &c).unwrap();
        layout
            .global_route
            .as_ref()
            .unwrap()
            .check(&t, &c, &layout)
            .unwrap();
        let (lo, hi) = layout.route(&t, &c).unwrap();
        layout.power(&t, lo, hi).unwrap();
        layout
            .finish_route(&t, layout.global_route.as_ref().unwrap().die(&t))
            .unwrap();
        let mut per_net = BTreeSet::new();
        let guide = layout.global_route.as_ref().unwrap();
        for p in &layout.pin_access {
            assert!(per_net.insert((&p.net, p.column)));
            let y = guide.channels[&p.net];
            assert!(y > t.y(0) && y < t.y(t.rows));
        }
        let rows: BTreeSet<_> = layout
            .instances
            .iter()
            .filter(|i| i.role == "active")
            .map(|i| i.row)
            .collect();
        assert!(rows.iter().all(|r| matches!(r,0..=7|10..=13)));
        assert!(rows.iter().any(|r| *r >= 10));
        let report = serde_json::to_value(guide).unwrap();
        assert_eq!(report["panel_tracks"], report["capacity"]);
        assert_eq!(report["overflow"], 0);
    }
}

#[test]
fn register_span_requires_banks_and_respects_escape_and_tracks() {
    let (c, mut t) = panel_fixture();
    assert_eq!(t.register_span_pct, 0);
    t.register_span_pct = 72;
    assert!(t.validate(&c).is_err());
    t.register_panels = true;
    t.register_span_pct = 101;
    assert!(t.validate(&c).is_err());
    t.register_span_pct = 72;
    t.timing_sweeps = 10;
    t.validate(&c).unwrap();
    let mut layout = Layout::default();
    layout.place(&t, &c).unwrap();
    layout
        .global_route
        .as_ref()
        .unwrap()
        .check(&t, &c, &layout)
        .unwrap();
    let (lo, hi) = layout.route(&t, &c).unwrap();
    layout.power(&t, lo, hi).unwrap();
    layout
        .finish_route(&t, layout.global_route.as_ref().unwrap().die(&t))
        .unwrap();
}

#[test]
fn control_anchor_uses_downstream_register_through_buffer_stages() {
    let gate = |kind: &str, name: &str, pin: &str, net: &str, out: &str| Gate {
        name: name.into(),
        kind: kind.into(),
        master: kind.into(),
        pins: BTreeMap::from([
            (pin.into(), net.into()),
            (if kind == "DFF" { "Q" } else { "Z" }.into(), out.into()),
        ]),
    };
    let c = Circuit {
        top: "anchor".into(),
        ports: vec![],
        instances: vec![
            gate("DFF", "r0", "D", "a", "q0"),
            gate("DFF", "r1", "D", "sf_buf_y", "q1"),
            gate("INV", "a", "A", "b", "sf_buf_x"),
            gate("INV", "c", "A", "sf_buf_x", "sf_buf_y"),
        ],
    };
    assert_eq!(panel::register_order(&c, false, false), vec![2, 3, 0, 1]);
    assert_eq!(panel::register_order(&c, false, true), vec![0, 1, 2, 3]);
}

#[test]
fn timing_ordering_respects_panel_and_escape_invariants() {
    let (c, mut t) = panel_fixture();
    t.timing_sweeps = 17;
    assert!(t.validate(&c).is_err());
    t.timing_sweeps = 16;
    t.validate(&c).unwrap();
    let mut l = Layout::default();
    l.place(&t, &c).unwrap();
    let pins = l
        .pin_access
        .iter()
        .map(|p| (&p.instance, &p.net, p.column))
        .collect::<Vec<_>>();
    let mut replay = Layout::default();
    replay.place(&t, &c).unwrap();
    assert_eq!(
        pins,
        replay
            .pin_access
            .iter()
            .map(|p| (&p.instance, &p.net, p.column))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        pins.len(),
        c.instances.iter().map(|i| i.pins.len()).sum::<usize>()
    );
    let (lo, hi) = l.route(&t, &c).unwrap();
    l.power(&t, lo, hi).unwrap();
    l.finish_route(&t, l.global_route.as_ref().unwrap().die(&t))
        .unwrap();
    t.panel_rows = None;
    t.panel_heights.clear();
    assert!(t.validate(&c).is_err());
}

#[test]
fn escape_area_extends_only_short_vertical_segments_on_grid() {
    let (c, mut t) = panel_fixture();
    let die = [0, 0, 1000, 1000];
    t.grid = 1;
    t.wire[1] = 54;
    t.separation = 154;
    let short = [100, 200, 154, 400];
    let adequate = [254, 200, 308, 420];
    let mut layout = Layout::default();
    layout.draw("a", "escape", t.metals[2], short);
    layout.draw("b", "escape", t.metals[2], adequate);
    layout.draw("a", "trunk", t.metals[3], short);
    layout.cut(&t, "a", 2, 127, 300);
    let via = layout.wires[3].rect;
    assert_eq!(t.escape_min_area_dbu2, 0);
    layout.finish_route(&t, die).unwrap();
    assert_eq!(layout.wires[0].rect, short);
    t.escape_min_area_dbu2 = 11_000;
    t.validate(&c).unwrap();
    layout.finish_route(&t, die).unwrap();
    assert_eq!(layout.wires[0].rect, [100, 198, 154, 402]);
    assert_eq!(layout.wires[1].rect, adequate);
    assert_eq!(layout.wires[2].rect, short);
    assert_eq!(layout.wires[3].rect, via);
    layout.finish_route(&t, die).unwrap();
    assert_eq!(layout.wires[0].rect, [100, 198, 154, 402]);
    t.grid = 2;
    t.escape_min_area_dbu2 = 54 * 204 + 1;
    let mut coarse = Layout::default();
    coarse.draw("a", "escape", t.metals[2], short);
    coarse.finish_route(&t, die).unwrap();
    assert_eq!(coarse.wires[0].rect, [100, 196, 154, 404]);
    t.escape_min_area_dbu2 = u64::MAX;
    assert!(t.validate(&c).is_err());
}

#[test]
fn minimum_area_rejects_reduced_end_clearance_or_die_overflow() {
    let (_, mut t) = panel_fixture();
    t.grid = 1;
    t.wire[1] = 54;
    t.separation = 154;
    t.escape_min_area_dbu2 = 11_000;
    let mut layout = Layout::default();
    layout.draw("a", "escape", t.metals[2], [100, 200, 154, 400]);
    layout.draw("b", "escape", t.metals[2], [100, 500, 154, 720]);
    assert!(
        layout
            .finish_route(&t, [0, 0, 1000, 1000])
            .unwrap_err()
            .contains("spacing")
    );
    let mut border = Layout::default();
    border.draw("a", "escape", t.metals[2], [100, 0, 154, 200]);
    assert!(
        border
            .finish_route(&t, [0, 0, 1000, 1000])
            .unwrap_err()
            .contains("outside")
    );
}

#[test]
fn reject_invalid_panel_metadata_and_boundary_pins() {
    let (c, mut t) = panel_fixture();
    for malformed in [vec![4, 4], vec![4, 3, 9], vec![4, 4, usize::MAX]] {
        t.panel_heights = malformed;
        assert!(t.validate(&c).is_err());
    }
    t.panel_heights.clear();
    for n in [0, 1, 3, 5, usize::MAX] {
        t.panel_rows = Some(n);
        assert!(t.validate(&c).is_err());
    }
    t.panel_rows = Some(4);
    t.rows = 516;
    assert!(t.validate(&c).is_err());
    t.rows = 16;
    t.local_ports = false;
    assert!(t.validate(&c).is_err());
    t.local_ports = true;
    t.refine_placement = true;
    assert!(t.validate(&c).is_err());
    t.refine_placement = false;
    t.validate(&c).unwrap();
    let gate = &c.instances[0];
    t.masters
        .get_mut(&gate.master)
        .unwrap()
        .pins
        .values_mut()
        .next()
        .unwrap()
        .pin[1] = 0;
    assert!(t.validate(&c).is_err());
}

#[test]
fn panel_checkpoints_stream_identical_layout() {
    let tmp = Scratch::new();
    let base = example();
    let mut p: Value = json_input(&fs::read(&base).unwrap()).unwrap();
    for f in ["rtl", "map", "library"] {
        let n = p[f].as_str().unwrap();
        fs::copy(base.parent().unwrap().join(n), tmp.0.join(n)).unwrap();
    }
    let mut t: Value = json_input(&fs::read(base.with_file_name("tech.json")).unwrap()).unwrap();
    for k in [
        "global_route",
        "local_ports",
        "center_ports",
        "register_panels",
    ] {
        t[k] = json!(true);
    }
    t["panel_rows"] = json!(4);
    t["panel_heights"] = json!([4, 6, 6]);
    t["rows"] = json!(16);
    let bytes = serde_json::to_vec(&t).unwrap();
    p["sha256"]["tech.json"] = json!(digest(&bytes));
    fs::write(tmp.0.join("tech.json"), bytes).unwrap();
    let project = tmp.0.join("project.json");
    fs::write(&project, serde_json::to_vec(&p).unwrap()).unwrap();
    check_pipeline(&project, None);
    let heights = estimate_panel_heights(&project, 4).unwrap();
    assert_eq!(heights.len(), 3);
    assert!(heights.iter().all(|n| *n >= 4 && n.is_multiple_of(2)));
    assert!(estimate_panel_heights(&project, 5).is_err());
    assert!(estimate_panel_heights(&project, 1024).is_err());
    for (key, value) in [
        ("signal_fanout", json!(4)),
        ("source_repeaters", json!(true)),
        ("repeat_nets", json!(["x"])),
        ("repeater_master", json!("INV_X1")),
    ] {
        let mut q = p.clone();
        q[key] = value;
        fs::write(&project, serde_json::to_vec(&q).unwrap()).unwrap();
        assert!(compile(&project, &tmp.0.join("invalid")).is_err());
        assert!(!tmp.0.join("invalid").exists());
    }
}

#[test]
fn pressure_and_column_masks_scale_to_twenty_thousand_logical_cells() {
    let (_, mut t) = panel_fixture();
    t.rows = 512;
    t.panel_heights.clear();
    // Contiguous mapped cells. No GDS export or large filler arrays needed to
    // test the extreme bit of the occupancy mask and the graph frontier.
    let c = Circuit {
        top: "stress".into(),
        ports: vec![],
        instances: (0..20_480)
            .map(|n| Gate {
                kind: "DFF".into(),
                master: "DFF_X1".into(),
                name: format!("reg_{n}"),
                pins: BTreeMap::from([
                    ("D".into(), format!("q{}", (n + 20_479) % 20_480)),
                    ("Q".into(), format!("q{n}")),
                    ("CLK".into(), "clk".into()),
                ]),
            })
            .collect(),
    };
    t.register_panels = true;
    let order = panel::register_order(&c, false, false);
    let r = panel::Reservation::new(&t, &c, &order);
    assert_eq!(r.row(order[20_479]), 508);
    let lower = r.mask("q0", 0);
    let upper = r.mask("q20478", 20_479);
    assert_eq!(lower & upper, 0);
    assert_eq!(upper, 1u128 << 127);
    let clk = "clk".to_string();
    assert_ne!(r.mask(&clk, 0) & r.mask(&clk, 20_479), 0);
    assert_eq!(r.mask(&clk, 0) | r.mask(&clk, 20_479), u128::MAX);
}

#[test]
fn reject_impossible_pitch_or_unserved_tail() {
    let mut tech: Tech =
        json_input(&fs::read(example().with_file_name("tech.json")).unwrap()).unwrap();
    for invalid in [0, -1, 10, 60, i64::MAX] {
        tech.tap_pitch_sites = Some(invalid);
        assert!(tech.tap_columns().is_err());
    }
}

fn placed_slots(l: &Layout) -> Value {
    json!({"gates":l.instances, "pins":l.pin_access,"plan":l.global_route})
}

#[test]
fn panel_budget_and_hold_geometry_reject_unbound_inputs() {
    let (c, mut t) = panel_fixture();
    t.congestion_effort = 5;
    assert!(t.validate(&c).is_err());
    t.congestion_effort = 1;
    t.validate(&c).unwrap();
    t.drive_outputs =
        serde_json::from_value(json!({"DFF":"Q","AND2":"Y","XOR2":"Y","INV":"Y"})).unwrap();
    let dff = c.instances.iter().find(|g| g.kind == "DFF").unwrap();
    for name in ["missing", dff.pins["Q"].as_str()] {
        t.hold_min_span_dbu.insert(name.to_owned(), 600);
        assert!(t.validate(&c).is_err());
        t.hold_min_span_dbu.clear();
    }
    t.sink_weights.insert(dff.pins["Q"].clone(), 4);
    assert!(t.validate(&c).is_err());
    t.timing_sweeps = 2;
    t.validate(&c).unwrap();
    t.sink_weights.insert(dff.pins["Q"].clone(), 33);
    assert!(t.validate(&c).is_err());
    t.sink_weights.clear();
    t.sink_weights.insert("missing".into(), 4);
    assert!(t.validate(&c).is_err());
    let tech = fs::read_to_string(example().with_file_name("tech.json")).unwrap();
    for invalid in [r#"{"a":1,"a":2}"#, r#"{"a":"500"}"#] {
        let raw = tech.replacen('{', &format!(r#"{{"hold_min_span_dbu":{invalid},"#), 1);
        assert!(json_input::<Tech>(raw.as_bytes()).is_err());
    }
}

#[test]
fn panel_pressure_is_recomputed_and_guide_checks_reject_changed_budget() {
    let (c, mut t) = panel_fixture();
    let mut legacy = Layout::default();
    legacy.place(&t, &c).unwrap();
    assert!(
        serde_json::to_value(&legacy.global_route)
            .unwrap()
            .get("congestion")
            .is_none()
    );
    t.congestion_effort = 1;
    t.validate(&c).unwrap();
    let mut l = Layout::default();
    l.place(&t, &c).unwrap();
    let g = l.global_route.as_ref().unwrap();
    g.check(&t, &c, &l).unwrap();
    let mut report = serde_json::to_value(g).unwrap();
    let pressure = panel::pressure(&t, &c, &l.pin_access);
    assert_eq!(report["congestion"]["peak_demand"], json!(pressure));
    let mut cost = 0;
    for (i, n) in pressure.into_iter().enumerate() {
        let (first, last) = panel::limits(&t, i);
        let capacity = (last - first + 1) as u64;
        assert_eq!(report["congestion"]["track_capacity"][i], capacity);
        assert!(n as u64 <= capacity);
        cost += (n as u64 * 1000 / capacity).pow(2);
    }
    assert_eq!(report["congestion"]["pressure_cost"], cost);
    report["congestion"]["pressure_cost"] = json!(cost + 1);
    assert!(
        serde_json::from_value::<global::Plan>(report)
            .unwrap()
            .check(&t, &c, &l)
            .is_err()
    );
    let mut replay = Layout::default();
    replay.place(&t, &c).unwrap();
    assert_eq!(placed_slots(&l), placed_slots(&replay));
    let (lo, hi) = l.route(&t, &c).unwrap();
    l.power(&t, lo, hi).unwrap();
    l.finish_route(&t, l.global_route.as_ref().unwrap().die(&t))
        .unwrap();
}

#[test]
fn short_data_paths_can_exchange_legal_slots_and_recover_exactly() {
    let (c, mut t) = panel_fixture();
    t.panel_rows = Some(t.rows);
    t.panel_heights.clear();
    t.drive_outputs =
        serde_json::from_value(json!({"DFF":"Q","AND2":"Y","XOR2":"Y","INV":"Y"})).unwrap();
    let mut l = Layout::default();
    l.place(&t, &c).unwrap();
    let original = placed_slots(&l);
    let mut found = false;
    for gate in c
        .instances
        .iter()
        .filter(|g| g.kind == "AND2" || g.kind == "XOR2")
    {
        let name = &gate.pins["Y"];
        if c.ports.contains(name) {
            continue;
        }
        t.hold_min_span_dbu.clear();
        t.hold_min_span_dbu
            .insert(name.clone(), t.right() - t.origin[0]);
        t.validate(&c).unwrap();
        let deficit = congestion::metrics(&t, &c, &l).target_shortfall_dbu[name];
        let swaps = congestion::refine(&t, &c, &mut l);
        if swaps.is_empty() {
            continue;
        }
        assert!(congestion::metrics(&t, &c, &l).target_shortfall_dbu[name] < deficit);
        for (i, item) in l.instances[..c.instances.len()].iter().enumerate() {
            assert_eq!(item.master, c.instances[i].master);
            assert_eq!(item.name, c.instances[i].name);
        }
        congestion::rollback(&t, &c, &mut l, swaps);
        assert_eq!(placed_slots(&l), original);
        found = true;
        break;
    }
    assert!(found);
}
#[test]
fn hold_wire_extends_data_trunk_without_moving_cells_or_taps() {
    let (c, mut t) = panel_fixture();
    t.panel_rows = Some(t.rows);
    t.panel_heights.clear();
    t.drive_outputs =
        serde_json::from_value(json!({"DFF":"Q","AND2":"Y","XOR2":"Y","INV":"Y"})).unwrap();
    let net = c
        .instances
        .iter()
        .filter(|g| g.kind == "AND2" || g.kind == "XOR2")
        .map(|g| &g.pins["Y"])
        .find(|n| !c.ports.contains(*n))
        .unwrap();
    let run = |tech: &Tech| -> Result<Layout> {
        tech.validate(&c)?;
        let mut l = Layout::default();
        l.place(tech, &c)?;
        l.global_route.as_ref().unwrap().check(tech, &c, &l)?;
        let (lo, hi) = l.route(tech, &c)?;
        l.power(tech, lo, hi)?;
        l.finish_route(tech, l.global_route.as_ref().unwrap().die(tech))?;
        Ok(l)
    };
    let original = run(&t).unwrap();
    let trunk = |l: &Layout| {
        l.wires
            .iter()
            .find(|w| w.net == *net && w.kind == "trunk")
            .unwrap()
            .rect
    };
    let before = trunk(&original);
    for delta in [t.grid * 100, -t.grid * 100] {
        t.hold_wire_dbu.insert(net.clone(), delta);
        let mut eco = run(&t).unwrap();
        let after = trunk(&eco);
        assert!(after[0] <= before[0] && after[2] >= before[2]);
        assert_eq!(after[2] - after[0], before[2] - before[0] + delta.abs());
        assert_eq!(json!(eco.instances), json!(original.instances));
        assert_eq!(json!(eco.pin_access), json!(original.pin_access));
        eco.check_hold_wires(&t).unwrap();
        let w = eco
            .wires
            .iter_mut()
            .find(|w| w.net == *net && w.kind == "trunk")
            .unwrap();
        w.rect[2] -= t.grid;
        assert!(eco.check_hold_wires(&t).is_err());
    }
    for delta in [0, 1, i64::MIN, t.right()] {
        t.hold_wire_dbu.insert(net.clone(), delta);
        assert!(run(&t).is_err());
    }
    t.hold_wire_dbu.clear();
    t.hold_wire_dbu.insert("missing".into(), t.grid);
    assert!(run(&t).is_err());
}
