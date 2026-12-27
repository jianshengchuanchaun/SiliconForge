//! Rebuild the timing matrix from the sealed, physically checked stream.
//! Sidecar reports are evidence for comparison, never inputs to the STA.
use super::*;
use sf_sta::mcmm::Targets;

/// Evaluate the original functional SDC and a stricter diagnostic clock period.
/// Targets are minimum positive slacks, in ps for hold and ns for setup.
pub fn analyze(root: &Path, hold_ps: f64, setup_ns: f64) -> Result<Value> {
    evaluate(root, Targets { hold_ps, setup_ns }, None)
}

/// Read a separate, operator-selected SDC as an additional mode. Its bytes are
/// pinned before and after STA. The original design constraints remain intact.
pub fn analyze_with_sdc(
    root: &Path,
    hold_ps: f64,
    setup_ns: f64,
    path: &Path,
    expected_sha256: &str,
) -> Result<Value> {
    let bytes = read(path, 1 << 20)?;
    if digest(&bytes) != expected_sha256 || bytes.is_empty() {
        return Err("Unexpected alternate SDC digest".into());
    }
    let second = std::str::from_utf8(&bytes).map_err(|_| "Invalid alternate SDC encoding")?;
    let result = evaluate(root, Targets { hold_ps, setup_ns }, Some(second))?;
    if read(path, 1 << 20)? != bytes {
        return Err("Alternate SDC changed during MCMM analysis".into());
    }
    Ok(result)
}

fn evaluate(root: &Path, target: Targets, alternate: Option<&str>) -> Result<Value> {
    target.validate()?;
    let db = open(root)?;
    let report = postfill::mcmm(&db, target, alternate)?;
    if open(root)?.current().head != db.current().head {
        return Err("Design changed during MCMM analysis".into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_targets_are_rejected_before_access() {
        let root = Path::new("does-not-exist");
        for (hold, setup) in [(-1., 0.), (0., f64::NAN), (f64::INFINITY, 1.8)] {
            assert!(analyze(root, hold, setup).unwrap_err().contains("targets"));
        }
    }

    #[test]
    fn changed_alternate_sdc_is_rejected_before_db_access() {
        let sdc = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sta/counter8.sdc");
        let err = analyze_with_sdc(
            Path::new("does-not-exist"),
            100.,
            1.8,
            &sdc,
            &"0".repeat(64),
        )
        .unwrap_err();
        assert!(err.contains("digest"));
    }

    #[test]
    #[ignore = "requires SF_MCMM_TRIAL, a verified, timed block with postfill artifacts"]
    fn pinned_mcmm_replay() {
        let trial = std::path::PathBuf::from(std::env::var_os("SF_MCMM_TRIAL").unwrap());
        let old = read_json(&trial.join("postfill/manifest.json")).unwrap();
        let m = analyze(&trial.join("db"), 100., 1.8).unwrap();
        assert_eq!(m["binding"], old["binding"]);
        assert_eq!(m["functional_files"], old["files"]);
        assert_eq!(m["mode_count"], 2);
        assert_eq!(m["distinct_rc_networks"], 1);
        assert_eq!(m["signoff"], false);
        let rows = m["scenarios"].as_array().unwrap();
        let n = m["corner_count"].as_u64().unwrap() as usize;
        assert_eq!(rows.len(), 2 * n);
        for (a, b) in rows[..n].iter().zip(&rows[n..]) {
            assert_eq!(a["hold_below_target"], b["hold_below_target"]);
            assert_eq!(a["hold_ps"], b["hold_ps"]);
            assert_eq!(a["spef_sha256"], b["spef_sha256"]);
            assert!(
                a["setup_below_target"].as_u64().unwrap()
                    <= b["setup_below_target"].as_u64().unwrap()
            );
        }
        assert_eq!(m["release_allowed"], false);
        let setup_ns = old["post"]["setup"]["wns_ns"].as_f64().unwrap();
        let hold_ps = old["post"]["hold"]["wns_ns"].as_f64().unwrap() * 1000.;
        assert!((m["hold_ps"].as_f64().unwrap() - hold_ps).abs() < 1e-8);
        assert!((m["setup_ns"].as_f64().unwrap() - (setup_ns - 0.05)).abs() < 1e-8);
        assert_eq!(
            m["target_met"],
            m["sta"] == "PASS" && hold_ps >= 100. && setup_ns - 0.05 >= 1.8
        );
        if let Some(file) = std::env::var_os("SF_MCMM_ALT_SDC") {
            let other = std::path::PathBuf::from(file);
            let pin = digest(&read(&other, 1 << 20).unwrap());
            let alt = analyze_with_sdc(&trial.join("db"), 100., 1.8, &other, &pin).unwrap();
            assert_eq!(alt["binding"], m["binding"]);
            assert_eq!(alt["functional_files"], m["functional_files"]);
            assert_eq!(alt["functional"], m["functional"]);
            assert_eq!(alt["alternate"]["sdc_sha256"], pin);
            assert_eq!(alt["generated_stress"], false);
            println!(
                "Alternate {} ps hold, {} ns setup",
                alt["alternate"]["hold_ps"], alt["alternate"]["setup_ns"]
            );
        }
        println!(
            "{} modes x {} PVT, {} ps hold, {} ns setup, {}",
            m["mode_count"], m["corner_count"], m["hold_ps"], m["setup_ns"], m["status"]
        );
    }
}
