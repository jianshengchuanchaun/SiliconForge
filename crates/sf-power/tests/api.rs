#[path = "../examples/synthetic/mod.rs"]
mod fixture;
use serde_json::json;
use std::path::PathBuf;
fn root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "sf-dc-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn analytic_solve_reports_both_supply_and_ground() {
    let p = root();
    std::fs::create_dir(&p).unwrap();
    let db = p.join("db");
    let mut m = fixture::make(&db).unwrap();
    let profile = p.join("model.json");
    sf_db::write_json(&profile, &m).unwrap();
    let out = p.join("report");
    let v = sf_power::analyze(&db, &profile, &out).unwrap();
    let n = |key: &str| v["worst_cell"][key].as_f64().unwrap();
    assert!((n("supply_loss_mv") - (7. + 14. * 6. / 20.)).abs() < 1e-8);
    assert!((n("ground_rise_mv") - (7. + 8. * 16. / 24.)).abs() < 1e-8);
    assert!((n("total_drop_mv") - (n("supply_loss_mv") + n("ground_rise_mv"))).abs() < 1e-8);
    assert_eq!(v["status"], "ESTIMATED_WITHIN_LIMITS");
    assert_eq!(v["release_allowed"], false);
    assert_eq!(v["em_violations"], 0);
    assert_eq!(v["ir_violations"], 0);
    assert!(sf_power::analyze(&db, &profile, &out).is_err());
    assert!(sf_power::analyze(&db, &profile, &db.join("bad")).is_err());
    m["current_ua"]["U"] = json!(2500.);
    let stress = p.join("stress.json");
    sf_db::write_json(&stress, &m).unwrap();
    let stressed = sf_power::analyze(&db, &stress, &p.join("loaded")).unwrap();
    assert_eq!(stressed["status"], "ESTIMATED_VIOLATIONS");
    assert_eq!(stressed["ir_violations"], 1);
    assert_eq!(stressed["em_violations"], 8);
    assert!((stressed["max_drop_mv"].as_f64().unwrap() - 2.5 * n("total_drop_mv")).abs() < 1e-8);
    std::fs::remove_dir_all(p).unwrap()
}

#[test]
fn invalid_pads_missing_load_tampered_geometry_and_model_are_rejected() {
    let p = root();
    std::fs::create_dir(&p).unwrap();
    let db = p.join("db");
    let m = fixture::make(&db).unwrap();
    for (i, (field, new)) in [
        ("/layout_sha256", json!("wrong")),
        ("/rail_label_datatype", json!(42)),
        ("/current_ua", json!({"other":0.1})),
        ("/current_ua/U", json!(-3)),
        ("/via/0/ohm", json!(0)),
        ("/metal/0/width_dbu", json!(42)),
        ("/sources_dbu/P/0/1", json!(299)),
        ("/sources_dbu/G", json!([[80, 100], [80, 100]])),
        ("/limit_source", json!("")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut data = m.clone();
        *data.pointer_mut(field).unwrap() = new;
        let config = p.join(format!("model-{i}.json"));
        sf_db::write_json(&config, &data).unwrap();
        assert!(
            sf_power::analyze(&db, &config, &p.join("report")).is_err(),
            "{field}"
        )
    }
    let cfg = p.join("model.json");
    sf_db::write_json(&cfg, &m).unwrap();
    std::fs::write(db.join("r4/artifacts/layout.gds"), b"tampered").unwrap();
    assert!(sf_power::analyze(&db, &cfg, &p.join("report")).is_err());
    assert!(!p.join("report").exists());
    std::fs::remove_dir_all(p).unwrap()
}

fn close(value: &serde_json::Value, expected: f64) {
    assert!(
        (value.as_f64().unwrap() - expected).abs() < 1e-8,
        "{value} vs {expected}"
    );
}

#[test]
fn explicit_contacts_temperature_and_activity_match_closed_form() {
    let p = root();
    std::fs::create_dir(&p).unwrap();
    let db = p.join("db");
    let mut m = fixture::contacted(fixture::make(&db).unwrap());
    let profile = p.join("model.json");
    sf_db::write_json(&profile, &m).unwrap();
    let v = sf_power::analyze(&db, &profile, &p.join("report")).unwrap();
    assert_eq!(v["status"], "ESTIMATED_WITHIN_LIMITS");
    assert_eq!(v["source_model"], "series_contacts");
    assert_eq!(v["release_allowed"], false);
    close(&v["total_current_ma"], 1.);
    close(&v["operating_point"]["switched_ma"], 0.4);
    close(&v["operating_point"]["ideal_die_min_drop_mv"], 7.);
    close(
        &v["operating_point"]["metal_per_square"][0]["effective_ohm"],
        1.5,
    );
    close(
        &v["operating_point"]["via_per_cut"][2]["effective_ohm"],
        1.5,
    );
    close(&v["worst_cell"]["supply_loss_mv"], 13.5);
    close(&v["worst_cell"]["ground_rise_mv"], 14.5);
    close(&v["max_drop_mv"], 28.);
    close(&v["supply"]["sources"][0]["contact_drop_mv"], 1.);
    close(&v["supply"]["sources"][0]["package_drop_mv"], 2.);
    close(&v["supply"]["contact_and_package_uw"], 3.);
    close(&v["return"]["dissipation_uw"], 14.5);
    m["operating_point"]["frequency_mhz"] = json!(200);
    m["operating_point"]["contacts"]["P"][0]["max_dc_ma"] = json!(0.7);
    let hot = p.join("high.json");
    sf_db::write_json(&hot, &m).unwrap();
    let v = sf_power::analyze(&db, &hot, &p.join("high")).unwrap();
    close(&v["max_drop_mv"], 39.2);
    close(&v["max_em_utilization"], 2.);
    assert_eq!(v["em_violations"], 1);
    assert_eq!(v["ir_violations"], 0);
    assert_eq!(v["supply"]["worst_em"]["kind"], "contact");
    assert_eq!(v["supply"]["contact_violations"], 1);
    assert_eq!(v["status"], "ESTIMATED_VIOLATIONS");
    std::fs::remove_dir_all(p).unwrap()
}

#[test]
fn unequal_feed_resistance_redistributes_on_die_current() {
    let p = root();
    std::fs::create_dir(&p).unwrap();
    let db = p.join("db");
    let mut m = fixture::contacted(fixture::make(&db).unwrap());
    let mut second = m["operating_point"]["contacts"]["P"][0].clone();
    second["id"] = json!("V2");
    second["layer"] = json!([4, 0]);
    second["xy_dbu"] = json!([1400, 2100]);
    m["operating_point"]["contacts"]["P"]
        .as_array_mut()
        .unwrap()
        .push(second);
    let mut before = 0.;
    for r in [2, 500] {
        m["operating_point"]["contacts"]["P"][0]["package_ohm"] = json!(r);
        let profile = p.join(format!("model-{r}.json"));
        sf_db::write_json(&profile, &m).unwrap();
        let v = sf_power::analyze(&db, &profile, &p.join(format!("report-{r}"))).unwrap();
        let first = v["supply"]["sources"][0]["current_ma"].as_f64().unwrap();
        let other = v["supply"]["sources"][1]["current_ma"].as_f64().unwrap();
        assert!((first + other - 1.).abs() < 1e-8);
        if r == 2 {
            before = other;
            assert!(first > other && other > 0.);
        } else {
            assert!(other > before && other > first);
        }
    }
    std::fs::remove_dir_all(p).unwrap()
}

#[test]
fn rejects_mixed_inputs_duplicate_names_unknown_layers_and_invalid_conditions() {
    let p = root();
    std::fs::create_dir(&p).unwrap();
    let db = p.join("db");
    let m = fixture::contacted(fixture::make(&db).unwrap());
    let out = p.join("invalid");
    for (i, (field, val)) in [
        ("/schema", json!("siliconforge.power-profile.v1")),
        ("/operating_point", json!(null)),
        ("/operating_point/dc_limits_c", json!(25)),
        ("/operating_point/materials/0/valid_max_c", json!(74)),
        ("/operating_point/materials/0/valid_min_c", json!(26)),
        ("/operating_point/materials/0/alpha_per_c", json!(-0.03)),
        ("/operating_point/materials/0/material", json!(" ")),
        ("/operating_point/materials/0/layer", json!([2, 0])),
        ("/operating_point/contacts/P/0/id", json!("G1")),
        ("/operating_point/contacts/P/0/layer", json!([1, 0])),
        ("/operating_point/contacts/P/0/xy_dbu", json!([1399, 1600])),
        ("/operating_point/contacts/P/0/xy_dbu", json!([1400, 2200])),
        ("/operating_point/contacts/P/0/package_ohm", json!(-0.2)),
        ("/operating_point/contacts/P/0/max_dc_ma", json!(0)),
        ("/operating_point/contacts/G", json!([])),
        ("/operating_point/activity/U/rises_per_cycle", json!(-1)),
        ("/operating_point/activity/U/load_ff", json!(-3)),
        ("/operating_point/activity/U/internal_ua", json!(-2)),
        ("/operating_point/activity", json!({})),
        ("/operating_point/frequency_mhz", json!(0)),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bad = m.clone();
        *bad.pointer_mut(field).unwrap() = val;
        let profile = p.join(format!("bad-{i}.json"));
        sf_db::write_json(&profile, &bad).unwrap();
        assert!(sf_power::analyze(&db, &profile, &out).is_err(), "{field}");
    }
    let mut mixed = m.clone();
    mixed["current_ua"] = json!({"U":1000.});
    let profile = p.join("mixed.json");
    sf_db::write_json(&profile, &mixed).unwrap();
    assert!(sf_power::analyze(&db, &profile, &out).is_err());
    let mut duplicated = m.clone();
    let first = m["operating_point"]["contacts"]["P"][0].clone();
    duplicated["operating_point"]["contacts"]["P"] = json!([first, first]);
    duplicated["operating_point"]["contacts"]["P"][1]["id"] = json!("V2");
    let profile = p.join("duplicate-pad.json");
    sf_db::write_json(&profile, &duplicated).unwrap();
    assert!(sf_power::analyze(&db, &profile, &out).is_err());
    let s = serde_json::to_string(&m).unwrap();
    let dup = s.replace(
        "\"U\":{",
        &format!("\"U\":{},\"U\":{{", m["operating_point"]["activity"]["U"]),
    );
    assert_ne!(s, dup);
    let profile = p.join("duplicate.json");
    std::fs::write(&profile, dup).unwrap();
    assert!(
        sf_power::analyze(&db, &profile, &out)
            .unwrap_err()
            .contains("duplicate key")
    );
    assert!(!out.exists());
    std::fs::remove_dir_all(p).unwrap()
}
