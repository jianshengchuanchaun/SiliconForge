//! The Calibre module runner writes a distinct ERC summary beside its ASCII
//! marker file. Verify both against the two completion records in the LVS log.
use super::{BTreeMap, Value};

pub(super) const DATABASE: &str = "ERC_results.asc";
pub(super) const SUMMARY: &str = "ERC_results.rep";

pub(super) fn selected(stage: &Value) -> bool {
    let pins = &stage["report_sha256"];
    stage["erc"]["evidence"]["format"] == "calibre.erc.summary"
        || pins.get(DATABASE).is_some()
        || pins.get(SUMMARY).is_some()
}

pub(super) fn recorded(stage: &Value) -> bool {
    let ev = &stage["erc"]["evidence"];
    let pins = &stage["report_sha256"];
    let Some(rules) = stage["erc"]["rules"].as_object().filter(|r| !r.is_empty()) else {
        return false;
    };
    let mut names = rules.keys().map(String::as_str).collect::<Vec<_>>();
    names.sort_unstable();
    let Some(count) = rules
        .values()
        .try_fold(0_u64, |sum, v| sum.checked_add(v.as_u64()?))
    else {
        return false;
    };
    let valid_pin = |name: &str| {
        pins[name]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && pins[name] == ev["context_sha256"][name]
    };
    pins.get("erc.db").is_none()
        && ev["format"] == "calibre.erc.summary"
        && ev["database"] == DATABASE
        && ev["checks_complete"] == true
        && ev["checks_executed"] == names.len()
        && ev["reported_count"] == count
        && stage["erc"]["count"] == count
        && ev["expanded_count"]
            .as_u64()
            .is_some_and(|n| n >= count && (n == 0) == (count == 0))
        && ev["executed_rules_sha256"] == super::digest(names.join("\n").as_bytes())
        && ev["expected_rules_sha256"].is_string()
        && ev["expected_rules_sha256"] == ev["executed_rules_sha256"]
        && stage["lvs"]["exit_code"] == 0
        && matches!(stage["lvs"]["status"].as_str(), Some("PASS" | "FAIL"))
        && stage["erc"]["tool_version"].is_string()
        && stage["erc"]["tool_version"] == stage["lvs"]["tool_version"]
        && [SUMMARY, "lvs.log", "lvs.report", "lvs.report.ext"]
            .iter()
            .all(|n| valid_pin(n))
}

fn totals(s: &str) -> Option<(u64, u64)> {
    let (a, b) = match s.trim().split_once('(') {
        Some((a, b)) => (a.trim(), b.strip_suffix(')')?),
        None => (s.trim(), s.trim()),
    };
    let raw = a.parse().ok()?;
    let flat = b.parse().ok()?;
    (raw <= flat && (raw == 0) == (flat == 0)).then_some((raw, flat))
}

pub(super) fn summary(
    text: &str,
    cell: &str,
    version: &str,
    rules: &BTreeMap<&str, u64>,
    counts: (u64, u64),
) -> Option<()> {
    let field = |prefix: &str| {
        let mut values = text
            .lines()
            .filter_map(|line| line.strip_prefix(prefix).map(str::trim));
        let value = values.next()?;
        values.next().is_none().then_some(value)
    };
    if field("=== CALIBRE::ERC-H ")? != "SUMMARY REPORT"
        || field("Layout Primary Cell:")? != cell
        || field("Calibre Version:")?.split_whitespace().next()? != version
        || totals(field("TOTAL Original Layer Geometries:")?)?.0 == 0
        || field("TOTAL ERC RuleChecks Executed:")?
            .parse::<usize>()
            .ok()?
            != rules.len()
        || totals(field("TOTAL ERC RuleCheck Results Generated:")?)? != counts
        || !text
            .trim_end()
            .lines()
            .next_back()?
            .starts_with("TOTAL ERC RuleCheck Results Generated:")
    {
        return None;
    }
    let mut lines = text.lines().map(str::trim);
    lines.find(|s| *s == "--- RULECHECK RESULTS STATISTICS")?;
    let mut seen = BTreeMap::new();
    let mut expanded = 0u64;
    loop {
        let row = lines.next()?;
        if row == "--- SUMMARY" {
            break;
        }
        if row.trim_matches(['-', ' ', '\t']).is_empty() {
            continue;
        }
        let (name, value) = row
            .strip_prefix("RULECHECK ")?
            .trim_start()
            .split_once(char::is_whitespace)?;
        let (raw, flat) = totals(
            value
                .trim_start_matches(['.', ' ', '\t'])
                .strip_prefix("TOTAL Result Count")?
                .trim_start()
                .strip_prefix('=')?,
        )?;
        expanded = expanded.checked_add(flat)?;
        if seen.insert(name, raw).is_some() {
            return None;
        }
    }
    (seen == *rules && expanded == counts.1).then_some(())
}

pub(super) fn enabled(log: &str, cell: &str, stage: &Value) -> bool {
    let Some(stack) = stage["erc"]["evidence"]["stack"]
        .as_str()
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let expected = [
        ("RUN_ERC", "RUN_ALL"),
        ("ERC_OTHER", "TRUE"),
        ("LAYOUT_PRIMARY", cell),
        ("BEOL_STACK", stack),
    ];
    let mut observed = [false; 4];
    let mut progress = 0;
    for line in log.lines() {
        if let Some(rest) = line.strip_prefix("setenv ") {
            let mut args = rest.split_ascii_whitespace();
            let Some(key) = args.next() else { continue };
            if let Some(i) = expected.iter().position(|(k, _)| *k == key) {
                if args.next() != Some(expected[i].1) || args.next().is_some() {
                    return false;
                }
                observed[i] = true;
            }
        }
        let next = if line.trim_end() == "CALIBRE HIERARCHICAL ERC" {
            1
        } else if line.starts_with("ERC PATHCHK completed.") {
            2
        } else if line.starts_with("CALIBRE HIERARCHICAL ERC completed.") {
            3
        } else if line.starts_with("--- GRAND TOTAL ")
            && line.contains("LVS COMPARE TOTAL")
            && line.contains("CPU TIME")
        {
            4
        } else {
            if progress == 4 && !line.trim().is_empty() {
                return false;
            }
            continue;
        };
        if next != progress + 1 {
            return false;
        }
        progress = next;
    }
    observed.into_iter().all(|v| v) && progress == 4
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn module_summary_checks_each_rule_and_expanded_total() {
        let report = "=== CALIBRE::ERC-H SUMMARY REPORT\nCalibre Version: v1\nLayout Primary Cell: DEMO\n\
            --- RULECHECK RESULTS STATISTICS\nRULECHECK TEST.A ... TOTAL Result Count = 1 (4)\n\
            RULECHECK TEST.B ... TOTAL Result Count = 0 (0)\n--- SUMMARY\n\
            TOTAL Original Layer Geometries: 100 (200)\nTOTAL ERC RuleChecks Executed: 2\n\
            TOTAL ERC RuleCheck Results Generated: 1 (4)\n";
        let rules = BTreeMap::from([("TEST.A", 1), ("TEST.B", 0)]);
        let accepted = |s: &str| summary(s, "DEMO", "v1", &rules, (1, 4)).is_some();
        assert!(accepted(report));
        for (old, new) in [
            ("v1", "v2"),
            ("DEMO", "OTHER"),
            ("TEST.A", "TEST.B"),
            ("1 (4)", "1 (3)"),
            ("TEST.B", "TEST.C"),
            ("Executed: 2", "Executed: 1"),
        ] {
            assert!(!accepted(&report.replacen(old, new, 1)));
        }
        assert!(!accepted(&format!("{report}execution aborted")));
    }

    #[test]
    fn settings_and_completion_must_match_the_recorded_scope() {
        let stage = json!({"erc":{"evidence":{"stack":"S"}}});
        let log = "setenv RUN_ERC RUN_ALL\nsetenv ERC_OTHER TRUE\nsetenv LAYOUT_PRIMARY DEMO\n\
            setenv BEOL_STACK S\nCALIBRE HIERARCHICAL ERC\nERC PATHCHK completed.\n\
            CALIBRE HIERARCHICAL ERC completed.\n--- GRAND TOTAL TEST LVS COMPARE TOTAL CPU TIME = 1\n";
        assert!(enabled(log, "DEMO", &stage));
        for (old, new) in [
            ("RUN_ALL", "NONE"),
            ("TRUE", "FALSE"),
            ("DEMO", "OTHER"),
            ("BEOL_STACK S", "BEOL_STACK OTHER"),
            ("PATHCHK completed", "PATHCHK failed"),
        ] {
            assert!(!enabled(&log.replace(old, new), "DEMO", &stage));
        }
        assert!(!enabled(
            &format!("setenv RUN_ERC NONE\n{log}"),
            "DEMO",
            &stage
        ));
        assert!(!enabled(&format!("{log}trailing activity"), "DEMO", &stage));
    }

    #[test]
    fn verify_final_module_and_reject_stale_counts_or_missing_summary() {
        use super::super::{digest, erc_view, recorded_erc_status, tests::fixture};
        use std::fs;
        let path = fixture("module-erc");
        let footer = "--- QUERY DATABASE = tmp TOP CELL = DEMO\n--- TOTAL RULECHECKS EXECUTED = 1\n\
            --- TOTAL RESULTS GENERATED = 0 (0)\n--- ERC RESULTS DATABASE FILE = ./ERC_results.asc (ASCII)\n\
            --- ERC SUMMARY REPORT FILE = ./ERC_results.rep\n";
        let log = format!(
            "setenv RUN_ERC RUN_ALL\nsetenv ERC_OTHER TRUE\nsetenv LAYOUT_PRIMARY DEMO\n\
            setenv BEOL_STACK S\nCALIBRE HIERARCHICAL ERC\nERC PATHCHK completed.\n\
            CALIBRE HIERARCHICAL ERC completed.\n{footer}{footer}--- GRAND TOTAL TEST LVS COMPARE TOTAL CPU TIME = 1\n"
        );
        let summary = "=== CALIBRE::ERC-H SUMMARY REPORT\nCalibre Version: v1\nLayout Primary Cell: DEMO\n\
            --- RULECHECK RESULTS STATISTICS\nRULECHECK CHECK.A ... TOTAL Result Count = 0 (0)\n\
            --- SUMMARY\nTOTAL Original Layer Geometries: 10 (20)\nTOTAL ERC RuleChecks Executed: 1\n\
            TOTAL ERC RuleCheck Results Generated: 0 (0)\n";
        let ext = "LAYOUT NAME: test ('DEMO')\nCALIBRE VERSION: v1\n";
        let lvs = format!("{ext}SOURCE NAME: test ('SRC')\n");
        let db = "DEMO 10000\nCHECK.A\n0 0 0\n";
        let mut pins = json!({});
        let context = [
            (SUMMARY, summary),
            ("lvs.log", log.as_str()),
            ("lvs.report", lvs.as_str()),
            ("lvs.report.ext", ext),
        ];
        for (name, text) in context {
            fs::write(path.join(name), text).unwrap();
            pins[name] = json!(digest(text.as_bytes()));
        }
        fs::write(path.join(DATABASE), db).unwrap();
        let scope = digest(b"CHECK.A");
        let mut stage = json!({"report_sha256":pins,
            "lvs":{"status":"PASS","tool_version":"v1","exit_code":0,
                "evidence":{"layout_primary":"DEMO","source_primary":"SRC"}},
            "erc":{"status":"PASS","tool_version":"v1","exit_code":0,"count":0,"rules":{"CHECK.A":0},
                "evidence":{"format":"calibre.erc.summary","database":DATABASE,
                    "context_sha256":pins,"database_sha256":digest(db.as_bytes()),
                    "stack":"S","primary":"DEMO","rdb_units_per_um":10000,
                    "reported_count":0,"expanded_count":0,"checks_complete":true,"checks_executed":1,
                    "expected_rules_sha256":scope,"executed_rules_sha256":scope}}});
        stage["report_sha256"][DATABASE] = json!(digest(db.as_bytes()));
        assert_eq!(recorded_erc_status(&stage), "PASS");
        assert_eq!(erc_view(&path, &stage, "DEMO")["status"], "PASS");
        let mut wrong = stage.clone();
        wrong["erc"]["count"] = json!(1);
        assert_eq!(recorded_erc_status(&wrong), "UNKNOWN");
        wrong = stage.clone();
        wrong["erc"]["evidence"]["stack"] = json!("OTHER");
        assert_eq!(erc_view(&path, &wrong, "DEMO")["status"], "UNKNOWN");
        for (name, text) in context.into_iter().chain([(DATABASE, db)]) {
            fs::remove_file(path.join(name)).unwrap();
            assert_eq!(erc_view(&path, &stage, "DEMO")["status"], "UNKNOWN");
            fs::write(path.join(name), text).unwrap();
        }
        for (name, _) in context.into_iter().chain([(DATABASE, db)]) {
            fs::remove_file(path.join(name)).unwrap();
        }
        fs::remove_dir(path).unwrap();
    }
}
