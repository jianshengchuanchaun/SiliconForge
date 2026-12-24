use super::*;
use serde_json::json;
fn parse(kind: Kind, v: &Value, h: &Heads) -> Result<Row, String> {
    assert_ne!(kind, Kind::Timing);
    verified_row(kind, v, h, Path::new("."))
}
fn pin(ch: &str) -> String {
    ch.repeat(64)
}
fn heads() -> Heads {
    Heads {
        stream: json!({"summary":{"top":"small","mapped_sha256":pin("a"),"rtl_sha256":pin("b")},
       "layout_sha256":pin("c"),"project_sha256":pin("d")}),
        stream_hash: pin("3"),
        lib: json!(pin("e")),
        verify: Some((pin("5"), json!(pin("6")))),
        timing: Value::Null,
        checks: json!({"lvs":"PASS","lvs_count":0,"source_sha256":pin("7"),"run_id":"a","stack":"A","stack_confirmed":false}),
    }
}
#[test]
fn formal_matches_state_count_and_mapping() {
    let h = heads();
    let mut proof = json!({"schema":"siliconforge.formal.v1","top":"small","release_allowed":false,
          "status":"EQUIVALENT","solver_result":"unsat","domain":"two_state_single_clock_transition",
          "binding":{"mapped_sha256":pin("a"),"rtl_sha256":pin("b"),"model_sha256":pin("2"),
             "state_map_sha256":pin("1"),"library_sha256":pin("e"),"stream_head":pin("3")},
          "state_bits":4,"outputs":2,"comparisons":6,"proved":6,"z3":"test"});
    assert!(!parse(Kind::Formal, &proof, &h).unwrap().warn);
    proof["proved"] = json!(5);
    assert!(parse(Kind::Formal, &proof, &h).is_err());
    proof["proved"] = json!(6);
    proof["binding"]["mapped_sha256"] = json!(pin("b"));
    assert!(parse(Kind::Formal, &proof, &h).is_err());
}
#[test]
fn power_scenarios_are_not_physical_verdicts() {
    let h = heads();
    let mut p = json!({"schema":"siliconforge.power.v1","status":"ESTIMATED_VIOLATIONS","top":"small",
       "estimated":true,"scope":"static_dc_standard_cell_grid","human_approval":"PENDING","waivers_applied":0,
       "release_allowed":false,"scenario":"test","max_drop_mv":45.,"ir_limit_mv":40.,
       "ir_violations":3,"max_em_utilization":0.5,"em_violations":0,
       "files":{"profile.json":pin("1"),"points.json":pin("4")},"total_current_ma":1.,"worst_cell":{"total_drop_mv":45.},
       "supply":{"sources":[{}],"em_violations":0},"return":{"sources":[{}],"em_violations":0},
       "binding":{"layout_sha256":pin("c"),"project_sha256":pin("d"),"stage":"stream",
          "stream_head":pin("3"),"profile_sha256":pin("1")}});
    assert!(parse(Kind::Power, &p, &h).unwrap().warn);
    p["status"] = json!("ESTIMATED_WITHIN_LIMITS");
    assert!(parse(Kind::Power, &p, &h).is_err());
    p["ir_violations"] = json!(0);
    p["max_drop_mv"] = json!(10.);
    p["worst_cell"]["total_drop_mv"] = json!(10.);
    assert!(!parse(Kind::Power, &p, &h).unwrap().warn);
    p["release_allowed"] = json!(true);
    assert!(parse(Kind::Power, &p, &h).is_err());
}
#[test]
fn pex_requires_checked_geometry_and_its_revision() {
    let mut h = heads();
    let mut p = json!({"schema":"siliconforge.pex.v1","status":"EXTRACTED","release_allowed":false,
       "engine":"test","nets":100,"capacitors":23,"resistors":19,"capacitance_ff":50.,
       "corner":"test","human_approval":"PENDING","files":{"net-rc.json":pin("2")},"receipt_sha256":pin("3"),
       "technology_sha256":pin("1"),"deck_sha256":pin("1"),"log_sha256":pin("1"),"netlist_sha256":pin("1"),
       "scope":"external_rc_inventory","sta_backannotated":false,"resistance_ohm":20.,
       "binding":{"top":"small","checked_sha256":pin("6"),"verify_head":pin("5"),"source_sha256":pin("7"),
       "run_id":"a","stack":"A","stack_confirmed":false}});
    assert!(!parse(Kind::Pex, &p, &h).unwrap().warn);
    let mut signed = p.clone();
    signed["negative_resistors"] = json!(2);
    assert!(parse(Kind::Pex, &signed, &h).is_err());
    signed["status"] = json!("REVIEW");
    assert!(parse(Kind::Pex, &signed, &h).unwrap().warn);
    let mut early = p.clone();
    early["extraction_stage"] = json!("r4");
    early["extraction_level"] = json!("gate");
    early["scope"] = json!("external_routed_signal_rc_inventory");
    early["extracted_layout_sha256"] = h.stream["layout_sha256"].clone();
    early["excluded_nets"] = json!(["VDD", "VSS", "NW", "PW"]);
    assert!(parse(Kind::Routed, &early, &h).is_ok());
    assert!(parse(Kind::Pex, &early, &h).is_err());
    assert!(parse(Kind::Routed, &p, &h).is_err());
    early["extracted_layout_sha256"] = json!(pin("6"));
    assert!(parse(Kind::Routed, &early, &h).is_err());
    p["binding"]["checked_sha256"] = json!(pin("c"));
    assert!(parse(Kind::Pex, &p, &h).is_err());
    p["binding"]["checked_sha256"] = json!(pin("6"));
    p["binding"]["source_sha256"] = json!(pin("1"));
    assert!(parse(Kind::Pex, &p, &h).is_err());
    p["binding"]["source_sha256"] = json!(pin("7"));
    h.verify = None;
    assert!(parse(Kind::Pex, &p, &h).is_err());
}
struct TimingCase {
    dir: PathBuf,
    heads: Heads,
    m: Value,
    plan: Value,
    t: Value,
}
impl TimingCase {
    fn new(external: bool) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "sf-spef-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut h = heads();
        h.stream["summary"]["active_count"] = json!(1);
        h.checks = json!({"lvs":"PASS","lvs_count":0,"drc":"PASS","drc_count":0,"erc":"PASS","erc_count":0,
            "source_sha256":pin("7"),"run_id":"a","stack":"A","stack_confirmed":true});
        let mut b = json!({"top":"small","verify_head":pin("5"),"checked_sha256":pin("6"),"stream_head":pin("3"),
            "layout_sha256":pin("c"),"project_sha256":pin("d"),"mapped_sha256":pin("a"),"sdc_sha256":pin("8"),
            "library_sha256":pin("e"),"run_id":"a","stack":"A","stack_confirmed":true,"source_sha256":pin("7")});
        h.timing = json!({"binding":b,"period_ns":10.0,"synthetic":false,"parasitics":{"nets":2},
            "corners":[{"corner":"one","nominal_v":1.0,"nominal_c":25.0}],"setup":{"endpoints":1},"hold":{"endpoints":1}});
        let mut source = json!({"corner":"one","spef_sha256":pin("d")});
        let mut item = json!({"corner":"one","spef":{"file":"signal.spef","sha256":pin("d")}});
        let (stage, mode, status, reasons) = if external {
            item["inventory"] = json!({"file":"inventory.json","sha256":pin("4")});
            source["inventory_sha256"] = json!(pin("4"));
            item["rc_corner"] = json!("typical");
            source["rc_corner"] = json!("typical");
            ("external_spef", "external", "PASS", json!([]))
        } else {
            (
                "spef_replay",
                "replay",
                "INCONCLUSIVE",
                json!(["LOCAL_REPLAY"]),
            )
        };
        b["stage"] = json!(stage);
        let plan = json!({"schema":"siliconforge.spef-plan.v1","verify_head":pin("5"),"checked_sha256":pin("6"),
             "source_sha256":pin("7"),"mode":mode,"corners":[item]});
        let m = json!({"schema":"siliconforge.backannotate.v1","top":"small","status":status,"external":external,
             "estimated":true,"release_allowed":false,"sta_backannotated":true,"human_approval":"PENDING",
             "timing_status":"PASS","review_reasons":reasons,"sources":[source],"binding":b,
             "coverage_pct":100,"nets":2,"terminals":4,"distinct_networks":1,"corners":1,"setup_ns":0.2,"hold_ns":0.1});
        let mut t = json!({"schema":"siliconforge.sta.v1","top":"small","status":status,"timing_status":"PASS",
            "review_reasons":reasons,"period_ns":10.0,"synthetic":false,"estimated":true,"release_allowed":false,
            "sta_backannotated":true,"timed_nets":2,"instances":1,"max_cap_violations":0,"max_slew_violations":0,
            "clamped_lookups":0,"mapped_sha256":pin("a"),"library_sha256":pin("e"),"sdc_sha256":pin("8"),
            "overloaded_pins_ff":{},"slow_pins_ps":{},"clamp_details":[],
            "setup":{"wns_ns":0.2,"arrival_ns":9.8,"required_ns":10.0,"tns_ns":0.0,"violations":0,"endpoints":1,"corner":"one","violating_endpoints":[]},
            "hold":{"wns_ns":0.1,"arrival_ns":0.3,"required_ns":0.2,"tns_ns":0.0,"violations":0,"endpoints":1,"corner":"one","violating_endpoints":[]},
            "parasitics":{"model":"spef-tree-elmore","coverage_pct":100,"nets":2,"terminals":4,
               "distinct_networks":1,"distinct_spef":1}});
        let mut c = t.clone();
        c["corner"] = json!("one");
        c["nominal_v"] = json!(1.0);
        c["nominal_c"] = json!(25.0);
        c["source_sha256"] = json!(pin("9"));
        c["parasitics"] = json!({"model":"spef-tree-elmore","coverage_pct":100,"nets":2,"terminals":4,"nodes":4,
            "sections":2,"timed_sinks":2,"internal_export":false,"unverified_producer":false,
            "spef_sha256":pin("d"),"network_sha256":pin("f"),"coupling_pairs":0});
        t["corners"] = json!([c]);
        let mut case = Self {
            heads: h,
            dir,
            m,
            plan,
            t,
        };
        case.save();
        case
    }

    fn save(&mut self) {
        let plan = serde_json::to_vec(&self.plan).unwrap();
        self.m["files"]["plan.json"] = json!(digest(&plan));
        self.m["binding"]["profile_sha256"] = json!(digest(&plan));
        self.t["binding"] = self.m["binding"].clone();
        let timing = serde_json::to_vec(&self.t).unwrap();
        self.m["files"]["timing.json"] = json!(digest(&timing));
        std::fs::write(self.dir.join("plan.json"), plan).unwrap();
        std::fs::write(self.dir.join("timing.json"), timing).unwrap();
    }

    fn check(&self) -> Result<Row, String> {
        verified_row(Kind::Timing, &self.m, &self.heads, &self.dir)
    }
}
impl Drop for TimingCase {
    fn drop(&mut self) {
        for name in ["plan.json", "timing.json"] {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}

#[test]
fn spef_replay_cannot_present_as_external_or_pass() {
    let mut case = TimingCase::new(false);
    let row = case.check().unwrap();
    assert!(row.warn && row.short.contains("回放"));
    case.m["status"] = json!("PASS");
    assert!(case.check().is_err());
    case.m["status"] = json!("INCONCLUSIVE");
    case.m["external"] = json!(true);
    assert!(case.check().is_err());
    let mut fake = TimingCase::new(true);
    fake.plan["mode"] = json!("replay");
    fake.save();
    assert!(fake.check().is_err());
}

#[test]
fn spef_requires_the_local_plan_and_timing_bytes() {
    let mut case = TimingCase::new(true);
    assert!(!case.check().unwrap().warn);
    for key in ["plan.json", "timing.json"] {
        let path = case.dir.join(key);
        std::fs::write(&path, b"{}").unwrap();
        assert!(case.check().is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(case.check().is_err());
        case.save();
    }
    case.m["hold_ns"] = json!(-0.1);
    assert!(case.check().is_err());
    case.m["hold_ns"] = json!(0.1);
    case.heads.checks["erc_count"] = json!(1);
    assert!(case.check().is_err());
    case.heads.checks["erc_count"] = json!(0);
    case.heads.checks["drc"] = json!("FAIL");
    assert!(case.check().is_err());
}

#[test]
fn spef_pass_rejects_inconsistent_sources_and_corner_evidence() {
    let mut case = TimingCase::new(true);
    let original = case.t.clone();
    for (path, mutated) in [
        ("/corners/0/hold/wns_ns", json!(-0.01)),
        ("/corners/0/hold/arrival_ns", json!(0.01)),
        ("/corners/0/nominal_c", json!(80.0)),
        ("/corners/0/source_sha256", json!(null)),
        ("/corners/0/hold/endpoints", json!(2)),
        ("/corners/0/setup/violations", json!(1)),
        ("/corners/0/setup/tns_ns", json!(-0.1)),
        ("/corners/0/slow_pins_ps", json!({"pin":1})),
        ("/corners/0/clamp_details", json!([{}])),
        ("/corners/0/max_slew_violations", json!(1)),
        ("/corners/0/clamped_lookups", json!(1)),
        ("/corners/0/parasitics/internal_export", json!(true)),
        ("/corners/0/parasitics/coverage_pct", json!(78)),
        ("/corners/0/parasitics/spef_sha256", json!(pin("f"))),
        ("/corners/0/parasitics/coupling_pairs", json!(1)),
        ("/corners/0/corner", json!("other")),
        ("/corners", json!([])),
    ] {
        case.t = original.clone();
        *case.t.pointer_mut(path).unwrap() = mutated;
        case.save();
        assert!(case.check().is_err(), "{path}");
    }
    case.t = original;
    case.plan["corners"][0]["inventory"]["sha256"] = json!(pin("7"));
    case.save();
    assert!(case.check().is_err());
}

#[test]
#[ignore = "requires a local replay and its verified database"]
fn operator_spef_replay() {
    let owner = Owner {
        db: PathBuf::from(std::env::var_os("SF_REPLAY_DB").unwrap()),
        expected: None,
    };
    let dir = PathBuf::from(std::env::var_os("SF_REPLAY_DIR").unwrap());
    let heads = Heads::read(&owner).unwrap();
    let report =
        serde_json::from_slice(&records::bytes(&dir.join("manifest.json"), 4).unwrap()).unwrap();
    let row = verified_row(Kind::Timing, &report, &heads, &dir).unwrap();
    assert!(row.warn && row.short.contains("回放"));
}

#[test]
#[ignore = "requires real local DB, formal and power results"]
fn load_formal_and_power_from_operator_db() {
    let path = |key: &str| PathBuf::from(std::env::var_os(key).unwrap());
    let db = path("SF_DC_TEST_DB");
    let dirs = [
        path("SF_DC_TEST_FORMAL"),
        path("SF_DC_TEST_POWER"),
        db.parent().unwrap().join("pex"),
        db.parent().unwrap().join("pex-routed"),
        db.parent().unwrap().join("backannotate"),
    ];
    let mut owner = Owner { db, expected: None };
    let rows = read_rows(&owner, &dirs);
    for row in rows.iter().take(2) {
        assert!(row.report.is_some(), "{}", row.detail)
    }
    owner.expected = Some(pin("8"));
    let invalid = read_rows(&owner, &dirs);
    assert!(invalid.iter().take(2).all(|r| r.report.is_none() && r.warn));
}
