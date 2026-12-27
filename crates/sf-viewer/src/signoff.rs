//! Local human review only. External reports never enter model or MCP context.
mod comparison;
mod module_erc;
mod preview;

use super::{ACCENT, App, MUTED, egui, sha256::digest};
use crate::theme;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 1024 * 1024;
const RUN_LIMIT: usize = 64 * LIMIT;

// Only the human-selected run path determines the root. No paths from the JSON are consulted.
pub(super) fn local_file(path: &Path) -> Result<File, &'static str> {
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("Parent traversal is not allowed.");
    }
    for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let info = fs::symlink_metadata(part).map_err(|_| "Missing local report or directory.")?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 {
                return Err("Linked directories and reports are not allowed.");
            }
        }
        if info.is_symlink() || (part == path && !info.is_file()) {
            return Err("Select a regular local file without symbolic links.");
        }
    }
    File::open(path).map_err(|_| "Cannot open report.")
}

struct Run {
    summary: Value,
    before: Option<[Report; 2]>,
    baseline: Option<[Report; 2]>,
    comparison: Option<comparison::Comparison>,
    waivers: Option<Waivers>,
}

fn run_label(value: &Value) -> Result<&str, &'static str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or("Missing or invalid run label.")
}

fn stage_summary(stage: &Value) -> Result<Value, &'static str> {
    let valid_hash = |hash: &Value| {
        hash.as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if !valid_hash(&stage["layout_sha256"]) {
        return Err("Missing or invalid layout SHA-256.");
    }
    let mut result = json!({"layout_sha256":stage["layout_sha256"]});
    for (kind, file) in [("drc", "drc.summary"), ("lvs", "lvs.report")] {
        let status = run_label(&stage[kind]["status"])?;
        let count = &stage[kind]["count"];
        if !match status {
            "PASS" => count == 0,
            "FAIL" => count.as_u64().is_some_and(|n| n > 0),
            "NOT_RUN" | "UNKNOWN" => count.is_null(),
            _ => false,
        } {
            return Err("Invalid check count.");
        }
        if status != "NOT_RUN" {
            let hash = &stage["report_sha256"][file];
            if !valid_hash(hash) {
                return Err("Missing or invalid report SHA-256.");
            }
            result["report_sha256"][file] = hash.clone();
        }
        result[kind] = json!({"status":status,"count":count});
        if kind == "drc"
            && let Some(n) = stage["drc"]["evidence"]["checks_executed"].as_u64()
        {
            result[kind]["checks_executed"] = n.into();
            if let Some(skipped) = stage["drc"]["evidence"]["checks_not_executed"].as_u64() {
                result[kind]["checks_not_executed"] = skipped.into();
            }
            if let Some(rules) = stage["drc"]["rules"].as_object() {
                let mut names: Vec<_> = rules
                    .iter()
                    .filter_map(|(k, v)| {
                        Some((
                            run_label(&Value::String(k.to_owned())).ok()?.to_owned(),
                            v.as_u64()?,
                        ))
                    })
                    .collect();
                names.sort_by_key(|v| std::cmp::Reverse(v.1));
                names.truncate(10);
                result[kind]["rules"] = json!(names);
            }
        }
    }
    Ok(result)
}

/// Quick result-list status. Opening Review also verifies the files themselves.
pub(super) fn recorded_erc_status(stage: &Value) -> &'static str {
    let data = &stage["erc"];
    let module = module_erc::selected(stage);
    let pin = &stage["report_sha256"][if module {
        module_erc::DATABASE
    } else {
        "erc.db"
    }];
    if module && !module_erc::recorded(stage) {
        return "UNKNOWN";
    }
    let ev = &data["evidence"];
    let hash = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if data.is_null() {
        return if pin.is_null() { "NOT_RUN" } else { "UNKNOWN" };
    }
    if !hash(pin) || ev["database_sha256"] != *pin || data["exit_code"] != 0 {
        return "UNKNOWN";
    }
    match data["status"].as_str() {
        Some("FAIL") if data["count"].as_u64().is_some_and(|n| n > 0) => "FAIL",
        Some("PASS")
            if data["count"] == 0
                && ev["checks_complete"] == true
                && hash(&ev["expected_rules_sha256"])
                && ev["expected_rules_sha256"] == ev["executed_rules_sha256"]
                && data["rules"].as_object().is_some_and(|r| {
                    let mut names = r.keys().map(String::as_str).collect::<Vec<_>>();
                    names.sort_unstable();
                    !r.is_empty()
                        && ev["checks_executed"] == r.len()
                        && r.values().all(|v| v == 0)
                        && ev["executed_rules_sha256"] == digest(names.join("\n").as_bytes())
                }) =>
        {
            "PASS"
        }
        _ => "UNKNOWN",
    }
}

// Preserve zero-hit rule blocks when checking the rule-set fingerprint. The
// shared marker reader separately validates ordinals, coordinates and scale.
fn erc_blocks(text: &str) -> Option<BTreeMap<&str, u64>> {
    let mut lines = text.lines().skip(1);
    let mut rules = BTreeMap::new();
    while let Some(name) = lines.next() {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let mut fields = lines.next()?.split_whitespace();
        let stored = fields.next()?.parse::<u64>().ok()?;
        let total = fields.next()?.parse::<u64>().ok()?;
        let notes = fields.next()?.parse::<usize>().ok()?;
        if stored != total
            || notes > 65536
            || rules.len() >= 65536
            || rules.insert(name, total).is_some()
        {
            return None;
        }
        for _ in 0..notes {
            lines.next()?;
        }
        for _ in 0..stored {
            let size = lines
                .next()?
                .split_whitespace()
                .nth(2)?
                .parse::<usize>()
                .ok()?;
            if !(1..=65536).contains(&size) {
                return None;
            }
            lines.nth(size - 1)?;
        }
    }
    (!rules.is_empty()).then_some(rules)
}

fn check_erc(dir: &Path, stage: &Value, cell: &str, view: &mut Value) -> Result<(), &'static str> {
    let pins = &stage["report_sha256"];
    let declared = &stage["erc"];
    let evidence = &declared["evidence"];
    let module = module_erc::selected(stage);
    let database = if module {
        module_erc::DATABASE
    } else {
        "erc.db"
    };
    if module && !module_erc::recorded(stage) {
        return Err("Incomplete module ERC evidence. Open the final, fully parsed run.");
    }
    let read = |name: &str| {
        let pin = pins[name].as_str().ok_or("Missing ERC evidence.")?;
        if name != database && !declared.is_null() && evidence["context_sha256"][name] != pin {
            return Err("ERC context hashes do not match this run.");
        }
        read_checked(local_file(&dir.join(name))?, Some(pin))
    };
    let text = read(database)?;
    let rules = erc_blocks(&text).ok_or("Malformed ERC rule blocks.")?;
    let count = rules
        .values()
        .try_fold(0u64, |sum, n| sum.checked_add(*n))
        .ok_or("ERC count overflow.")?;
    let db = crate::markers::parse(text.as_bytes(), cell, count)
        .map_err(|_| "Invalid ERC top, count or geometry.")?;
    let names = rules.keys().copied().collect::<Vec<_>>().join("\n");
    let scope = digest(names.as_bytes());
    view["primary"] = json!(cell);
    view["rdb_units_per_um"] = json!(db.units as u64);
    view["database_sha256"] = pins[database].clone();
    view["database"] = json!(database);
    view["reported_count"] = json!(count);
    view["rules"] = json!(rules);
    let log = read("lvs.log")?;
    let report = read("lvs.report")?;
    let ext = read("lvs.report.ext")?;
    let module_summary = if module {
        read(module_erc::SUMMARY)?
    } else {
        String::new()
    };
    let shorts = if pins.get("lvs.report.shorts").is_some() {
        read("lvs.report.shorts")?
    } else {
        String::new()
    };
    let mut lvs_difference = false;
    for (is_report, input) in [
        (false, &text),
        (false, &module_summary),
        (false, &log),
        (false, &ext),
        (true, &report),
        (false, &shorts),
    ] {
        for line in input.lines() {
            let upper = line.trim().to_ascii_uppercase();
            if is_report
                && stage["lvs"]["status"] == "FAIL"
                && upper.starts_with("ERROR:")
                && (module || !upper.contains("INSTANCES"))
                && matches!(
                    upper
                        .split_ascii_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .as_str(),
                    "ERROR: DIFFERENT NUMBERS OF NETS."
                        | "ERROR: DIFFERENT NUMBERS OF NETS (SEE BELOW)."
                        | "ERROR: CONNECTIVITY ERRORS."
                        | "ERROR: CONNECTIVITY ERRORS (SEE BELOW)."
                        | "ERROR: DIFFERENT NUMBERS OF INSTANCES."
                        | "ERROR: DIFFERENT NUMBERS OF INSTANCES (SEE BELOW)."
                )
            {
                lvs_difference = true;
                continue;
            }
            if upper.contains("ERROR IN PATHCHK")
                || upper.contains("INVALID PATHCHK")
                || upper.contains("OPERATION ABORTED")
                || upper.contains("REQUIRED BY ERC OPERATIONS DO NOT EXIST")
                || matches!(
                    upper
                        .trim_start_matches(['-', ' ', '\t'])
                        .split(|c: char| !c.is_ascii_alphanumeric())
                        .next(),
                    Some("ERROR" | "FATAL" | "ABORTED" | "INCOMPLETE" | "TERMINATED")
                )
                || ((upper.contains("ERC ") || upper.contains("PATHCHK"))
                    && [
                        "FAILED",
                        "SKIPPED",
                        "DISABLED",
                        "NOT EXECUTED",
                        "ABORTED",
                        "INVALID",
                        "ERROR",
                    ]
                    .iter()
                    .any(|k| {
                        if !module || k.contains(' ') {
                            upper.contains(*k)
                        } else {
                            // Several rule identifiers include "_ERROR". Only
                            // standalone diagnostics are execution failures.
                            upper
                                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                                .any(|word| word == *k)
                        }
                    }))
            {
                return Err(
                    "ERC or PATHCHK was interrupted. The reported marker total is inconclusive.",
                );
            }
        }
    }
    let summaries: Vec<_> = log
        .lines()
        .filter(|s| s.starts_with("--- "))
        .map(|s| s.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let mut found = 0;
    let mut expanded = None;
    let db_line = if module {
        "--- ERC RESULTS DATABASE FILE = ./ERC_results.asc (ASCII)"
    } else {
        "--- ERC RESULTS DATABASE FILE = erc.db (ASCII)"
    };
    for group in summaries.windows(if module { 5 } else { 4 }) {
        if group[3] != db_line
            || (module && group[4] != "--- ERC SUMMARY REPORT FILE = ./ERC_results.rep")
        {
            continue;
        }
        let row = group[2]
            .strip_prefix("--- TOTAL RESULTS GENERATED = ")
            .ok_or("Missing ERC results total.")?;
        let (raw, flat) = row
            .split_once(" (")
            .map_or((row, row), |(a, b)| (a, b.strip_suffix(')').unwrap_or("")));
        let n = flat
            .parse::<u64>()
            .map_err(|_| "Invalid ERC results total.")?;
        if !group[0].starts_with("--- QUERY DATABASE = ")
            || !group[0].ends_with(&format!(" TOP CELL = {cell}"))
            || group[1] != format!("--- TOTAL RULECHECKS EXECUTED = {}", rules.len())
            || raw.parse::<u64>().ok() != Some(count)
            || n < count
            || (n == 0) != (count == 0)
            || expanded.is_some_and(|prior| prior != n)
        {
            return Err("ERC transcript and database disagree.");
        }
        expanded = Some(n);
        found += 1;
    }
    let matches_top = |line: &str| {
        line.trim_end().ends_with(&format!("('{cell}')"))
            || line.trim_end().ends_with(&format!("(\"{cell}\")"))
    };
    for input in [&report, &ext] {
        let mut layout = input.lines().filter(|s| s.starts_with("LAYOUT NAME:"));
        let mut version = input
            .lines()
            .filter_map(|s| s.strip_prefix("CALIBRE VERSION:"));
        if !layout.next().is_some_and(matches_top)
            || layout.next().is_some()
            || version
                .next()
                .and_then(|s| s.split_whitespace().next())
                .is_none_or(|v| stage["lvs"]["tool_version"] != v)
            || version.next().is_some()
        {
            return Err("ERC extraction top or version mismatch.");
        }
    }
    let mut active = log
        .lines()
        .filter_map(|s| s.trim_start().strip_prefix("#DEFINE ERCCHECK "));
    let mut primary = log
        .lines()
        .filter_map(|s| s.strip_prefix("LAYOUT PRIMARY "));
    let enabled = if module {
        let source = run_label(&stage["lvs"]["evidence"]["source_primary"])?;
        let mut source_rows = report.lines().filter(|s| s.starts_with("SOURCE NAME:"));
        source_rows.next().is_some_and(|s| {
            s.trim_end().ends_with(&format!("('{source}')"))
                || s.trim_end().ends_with(&format!("(\"{source}\")"))
        }) && source_rows.next().is_none()
            && module_erc::enabled(&log, cell, stage)
            && module_erc::summary(
                &module_summary,
                cell,
                stage["lvs"]["tool_version"]
                    .as_str()
                    .ok_or("Missing tool version.")?,
                &rules,
                (count, expanded.ok_or("Missing expanded ERC total.")?),
            )
            .is_some()
            && summaries
                .iter()
                .filter(|s| s.starts_with("--- ERC SUMMARY REPORT FILE "))
                .count()
                == 2
    } else {
        active.next().and_then(|s| s.split_whitespace().next()) == Some("YES")
            && active.next().is_none()
            && primary
                .next()
                .is_some_and(|s| s.trim().trim_matches(['\'', '"']) == cell)
            && primary.next().is_none()
            && log.contains("ERC MAXIMUM RESULTS ALL")
    };
    if found != 2
        || !enabled
        || summaries
            .iter()
            .filter(|s| s.starts_with("--- ERC RESULTS DATABASE FILE "))
            .count()
            != 2
        || summaries
            .iter()
            .filter(|s| s.starts_with("--- TOTAL RULECHECKS EXECUTED "))
            .count()
            != 2
        || summaries
            .iter()
            .filter(|s| s.starts_with("--- TOTAL RESULTS GENERATED "))
            .count()
            != 2
        || !log.contains("CALIBRE HIERARCHICAL ERC completed.")
        || !log.contains("ERC PATHCHK completed.")
        || !log.contains("--- GRAND TOTAL ")
        || stage["lvs"]["exit_code"] != 0
        || stage["lvs"]["evidence"]["layout_primary"] != cell
        || (!module && stage["lvs"]["evidence"]["source_primary"] != cell)
        || !matches!(stage["lvs"]["status"].as_str(), Some("PASS" | "FAIL"))
    {
        return Err("Incomplete ERC execution evidence.");
    }
    view["expanded_count"] = json!(expanded);
    view["checks_executed"] = json!(rules.len());
    view["executed_rules_sha256"] = json!(scope);
    // An older parser treated two specific LVS differences as ERC execution
    // failures. Re-reading a complete marker set can only expose a failure.
    let prior_warning = !module
        && lvs_difference
        && count > 0
        && declared["status"] == "UNKNOWN"
        && declared["exit_code"] == 0
        && evidence["reason"] == "erc_or_pathchk_execution_error"
        && evidence["database_sha256"] == pins["erc.db"]
        && evidence["primary"] == cell
        && evidence["rdb_units_per_um"] == view["rdb_units_per_um"]
        && declared["rules"] == view["rules"]
        && evidence["reported_count"] == count
        && evidence["reported_rules_sha256"] == scope
        && evidence["reported_checks"] == rules.len();
    if prior_warning {
        view["previous_status"] = json!("UNKNOWN");
    }
    if !declared.is_null()
        && !prior_warning
        && (declared["count"] != count
            || declared["rules"] != view["rules"]
            || evidence["primary"] != cell
            || evidence["rdb_units_per_um"] != view["rdb_units_per_um"]
            || evidence["executed_rules_sha256"] != scope
            || evidence["checks_executed"] != rules.len()
            || evidence["expanded_count"] != view["expanded_count"]
            || recorded_erc_status(stage) != if count > 0 { "FAIL" } else { "PASS" })
    {
        return Err("ERC evidence or enabled rule set is unconfirmed.");
    }
    if count == 0 && declared.is_null() {
        return Err("Legacy result has no verified list of enabled ERC checks.");
    }
    view["status"] = json!(if count > 0 { "FAIL" } else { "PASS" });
    view["count"] = json!(count);
    Ok(())
}

fn erc_view(dir: &Path, stage: &Value, cell: &str) -> Value {
    if stage["erc"].is_null()
        && stage["report_sha256"]["erc.db"].is_null()
        && !module_erc::selected(stage)
    {
        return json!({"status":"NOT_RUN","count":null});
    }
    let mut view = json!({"status":"UNKNOWN","count":null});
    if let Err(reason) = check_erc(dir, stage, cell, &mut view) {
        view["reason"] = json!(reason);
    }
    view
}

/// These labels describe an external condition recorded by the module runner.
/// It is not evidence of a physical connection or a release decision.
pub(super) fn module_note(data: &Value) -> Option<String> {
    if data["scope"] != "hierarchical_block" {
        return None;
    }
    if data["bias"] == "unspecified" {
        return Some("Module · external body bias unspecified".into());
    }
    if let Some(rails) = data["external_voltage_assumptions"].as_object()
        && (1..=8).contains(&rails.len())
        && rails.iter().all(|(name, v)| {
            !name.is_empty()
                && name.len() <= 64
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && v.is_number()
        })
    {
        let values = rails
            .iter()
            .map(|(name, value)| format!("{name} {value} V"))
            .collect::<Vec<_>>();
        return Some(format!(
            "Module · assumed external voltages · {}",
            values.join(" · ")
        ));
    }
    Some("Module checks · local scope".into())
}

impl Run {
    fn show(&self, ui: &mut egui::Ui, locator: &mut crate::locator::Locator) {
        let data = &self.summary;
        ui.strong(format!(
            "{}  ·  {}  ·  {}",
            data["run_id"].as_str().unwrap(),
            data["cell"].as_str().unwrap(),
            data["outcome"].as_str().unwrap()
        ));
        ui.label(format!(
            "GDS matches {} · Report SHA-256 verified",
            data["matched_layouts"].as_str().unwrap()
        ));
        ui.colored_label(
            crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
            "External run · Origin unauthenticated · No release approval",
        );
        if let Some(note) = module_note(data) {
            ui.small(note);
        }
        let last = if data["recheck"].is_null() {
            &data["checked"]
        } else {
            &data["recheck"]
        };
        for (label, stage) in [
            ("Input", "checked"),
            ("Reference", "baseline"),
            ("Candidate", "recheck"),
        ] {
            if data[stage].is_null() {
                continue;
            }
            let row = &data[stage];
            ui.horizontal_wrapped(|ui| {
                ui.strong(label);
                for (kind, title) in [("drc", "DRC"), ("lvs", "LVS"), ("erc", "ERC")] {
                    let status = row[kind]["status"].as_str().unwrap_or("UNKNOWN");
                    let count = row[kind]["count"].as_u64();
                    let palette = crate::theme::palette(ui);
                    let background = palette.raised;
                    let color = match (status, count) {
                        ("PASS", Some(0)) => palette.good,
                        ("FAIL", _) => palette.bad,
                        _ => palette.muted,
                    };
                    let number = count.map_or_else(String::new, |n| format!("  ·  {n}"));
                    egui::Frame::new()
                        .fill(background)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .corner_radius(4.)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("{title}  {status}{number}"))
                                    .strong()
                                    .color(color),
                            );
                        })
                        .response
                        .on_hover_text(match kind {
                            "drc" => "External DRC report · original marker count",
                            "lvs" => "External LVS report · incorrect cells",
                            _ => "Electrical rule checks · original ERC marker count",
                        });
                }
            });
        }
        if let Some(n) = last["drc"]["checks_executed"].as_u64() {
            let skipped = last["drc"]["checks_not_executed"]
                .as_u64()
                .filter(|s| *s > 0)
                .map(|s| format!(" · {s} not executed"))
                .unwrap_or_default();
            ui.label(format!("DRC · {n} rule checks executed{skipped}"));
            if let Some(rules) = last["drc"]["rules"].as_array().filter(|r| !r.is_empty()) {
                egui::CollapsingHeader::new("Most frequent results").show(ui, |ui| {
                    for r in rules {
                        let name = r[0].as_str().unwrap_or_default();
                        let line = format!("{}   × {}", name, r[1]);
                        if locator.can_locate(name) {
                            if ui.link(line).on_hover_text(locator.hint()).clicked() {
                                locator.request(name.to_owned());
                            }
                        } else {
                            ui.monospace(line);
                        }
                    }
                });
            }
        }
        if last["drc"]["status"] == "FAIL" || last["drc"]["count"].as_u64().unwrap_or(0) > 0 {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_RED),
                "DRC errors remain.",
            );
        } else if last["drc"]["status"] == "PASS" && last["drc"]["count"] == 0 {
            ui.label("External run reports zero DRC errors.");
        } else {
            ui.label("DRC result unavailable.");
        }
        if let Some(reason) = last["erc"]["reason"].as_str() {
            ui.colored_label(crate::theme::color(ui, egui::Color32::LIGHT_YELLOW), reason);
        }
        if last["erc"]["previous_status"] == "UNKNOWN" {
            ui.small("Rechecked ERC evidence shows errors. The original record remains UNKNOWN.");
        }
        for (title, key) in [
            ("Input", "checked"),
            ("Reference", "baseline"),
            ("Candidate", "recheck"),
        ] {
            let erc = &data[key]["erc"];
            if let Some(rules) = erc["rules"].as_object() {
                egui::CollapsingHeader::new(format!("{title} ERC · {} rule blocks", rules.len()))
                    .show(ui, |ui| {
                        if let Some(reason) = erc["reason"].as_str() {
                            ui.colored_label(
                                crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
                                reason,
                            );
                        }
                        ui.label(format!(
                            "{}  ·  {} units/µm  ·  {} markers in {}",
                            erc["primary"].as_str().unwrap_or_default(),
                            erc["rdb_units_per_um"],
                            erc["reported_count"],
                            erc["database"].as_str().unwrap_or_default()
                        ));
                        ui.small(format!(
                            "SHA-256  {}",
                            erc["database_sha256"].as_str().unwrap_or_default()
                        ));
                        egui::ScrollArea::both()
                            .id_salt(("erc", key))
                            .max_height(110.)
                            .show(ui, |ui| {
                                let mut sorted: Vec<_> = rules.iter().collect();
                                sorted.sort_by_key(|(_, n)| {
                                    std::cmp::Reverse(n.as_u64().unwrap_or(0))
                                });
                                for (rule, n) in sorted {
                                    ui.monospace(format!("{rule}   × {n}"));
                                }
                            });
                    });
            }
        }
        if let Some(reports) = &self.before {
            reports[0].show(ui, "Initial DRC", false);
            reports[1].show(ui, "Initial LVS", false);
        }
        if let Some(reports) = &self.baseline {
            reports[0].show(ui, "Reference DRC", false);
            reports[1].show(ui, "Reference LVS", false);
        }
    }
}

struct Report {
    name: String,
    lines: Vec<String>,
}

fn read_text(reader: impl Read) -> Result<String, &'static str> {
    read_checked(reader, None)
}

fn run_bytes(path: &Path) -> Result<Vec<u8>, &'static str> {
    let mut raw = Vec::new();
    local_file(path)?
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| "Cannot read run JSON.")?;
    if raw.is_empty() || raw.len() > LIMIT {
        return Err("Run JSON is empty or larger than 1 MiB.");
    }
    Ok(raw)
}

fn read_checked(reader: impl Read, expected: Option<&str>) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    let max = if expected.is_some() { RUN_LIMIT } else { LIMIT };
    reader
        .take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read report.")?;
    if bytes.len() > max {
        return Err("Report exceeds the local size limit.");
    }
    if expected.is_some_and(|hash| digest(&bytes) != hash) {
        return Err("Report SHA-256 mismatch. Open the original, complete run.");
    }
    let text = String::from_utf8(bytes).map_err(|_| "Select a UTF-8 text report.")?;
    let text = if expected.is_some() {
        text.replace('\u{000c}', "\n")
    } else {
        text
    };
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err("Empty or binary report. Select a UTF-8 text file.");
    }
    Ok(text.to_owned())
}

impl Report {
    fn load(path: &Path) -> Result<Self, &'static str> {
        Self::read(path, None)
    }
    fn read(path: &Path, expected: Option<&str>) -> Result<Self, &'static str> {
        let file = local_file(path)?;
        Ok(Self {
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            lines: read_checked(file, expected)?
                .lines()
                .map(str::to_owned)
                .collect(),
        })
    }
    fn reference(&self) -> Value {
        json!({"file":self.name,"association":"UNVERIFIED"})
    }
    fn bound(dir: &Path, stage: &Value, file: &str) -> Result<Self, &'static str> {
        let hash = stage["report_sha256"][file]
            .as_str()
            .ok_or("Missing report SHA-256.")?;
        Self::read(&dir.join(file), Some(hash))
    }
    fn pair(dir: &Path, stage: &Value) -> Result<[Self; 2], &'static str> {
        Ok([
            Self::bound(dir, stage, "drc.summary")?,
            Self::bound(dir, stage, "lvs.report")?,
        ])
    }
    fn show(&self, ui: &mut egui::Ui, kind: &str, expanded: bool) {
        egui::CollapsingHeader::new(format!("View {kind} text"))
            .default_open(expanded)
            .show(ui, |ui| {
                let height = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::both()
                    .id_salt((kind, &self.name))
                    .max_height(132.)
                    .show_rows(ui, height, self.lines.len(), |ui, range| {
                        for line in &self.lines[range] {
                            ui.add(
                                egui::Label::new(egui::RichText::new(line).monospace())
                                    .extend()
                                    .selectable(true),
                            );
                        }
                    });
            });
    }
}

struct WaiverRule {
    name: String,
    count: u64,
    selected: bool,
}

struct Waivers {
    stage: &'static str,
    result_file: PathBuf,
    result_hash: String,
    rules: Vec<WaiverRule>,
    filter: String,
    selected_only: bool,
}

// Use the hash-bound global table, not the abbreviated rule list from result.json
// or the per-cell breakdown. Hierarchical counts are the review unit.
fn waiver_rules(report: &Report, cell: &str, drc: &Value) -> Option<Vec<WaiverRule>> {
    let unique = |prefix: &str| {
        let mut lines = report
            .lines
            .iter()
            .filter_map(|line| line.trim().strip_prefix(prefix).map(str::trim));
        let first = lines.next()?;
        lines.next().is_none().then_some(first)
    };
    let counts = |text: &str| {
        let (raw, expanded) = match text.split_once('(') {
            Some((a, b)) => (a.trim(), b.strip_suffix(')')?),
            None => (text, text),
        };
        let raw = raw.parse::<u64>().ok()?;
        let expanded = expanded.parse::<u64>().ok()?;
        (expanded >= raw && (raw == 0) == (expanded == 0)).then_some((raw, expanded))
    };
    let evidence = &drc["evidence"];
    let expected = unique("TOTAL DRC RuleChecks Executed:")?
        .parse::<u64>()
        .ok()?;
    let total = counts(unique("TOTAL DRC Results Generated:")?)?;
    if unique("Layout Primary Cell:")? != cell
        || drc["status"] != "FAIL"
        || drc["count"] != total.0
        || evidence["checks_executed"] != expected
        || (!evidence["primary"].is_null() && evidence["primary"] != cell)
        || (!drc["exit_code"].is_null() && drc["exit_code"] != 0)
    {
        return None;
    }
    let mut lines = report.lines.iter().map(|line| line.trim());
    lines.find(|&s| s == "--- RULECHECK RESULTS STATISTICS")?;
    let mut entries = BTreeMap::new();
    let mut subtotal = (0u64, 0u64);
    loop {
        let line = lines.next()?;
        if matches!(
            line,
            "--- RULECHECK RESULTS STATISTICS (BY CELL)" | "--- SUMMARY"
        ) {
            break;
        }
        if line.trim_matches([' ', '-', '\t']).is_empty() {
            continue;
        }
        let row = line
            .strip_prefix("RULECHECK")?
            .strip_prefix(char::is_whitespace)?
            .trim_start();
        let (name, rest) = row.split_once(char::is_whitespace)?;
        if name.is_empty() || name.len() > 512 || !name.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let rest = rest.trim_start_matches(['.', ' ', '\t']);
        let count = if rest == "NOT EXECUTED" {
            None
        } else {
            let (n, m) = counts(
                rest.strip_prefix("TOTAL Result Count")?
                    .trim_start()
                    .strip_prefix('=')?
                    .trim(),
            )?;
            subtotal.0 = subtotal.0.checked_add(n)?;
            subtotal.1 = subtotal.1.checked_add(m)?;
            Some(n)
        };
        if entries.insert(name, count).is_some() {
            return None;
        }
    }
    let executed: Vec<_> = entries
        .iter()
        .filter_map(|(name, n)| n.map(|_| *name))
        .collect();
    if subtotal != total
        || executed.len() as u64 != expected
        || (!evidence["checks_not_executed"].is_null()
            && evidence["checks_not_executed"] != entries.len() - executed.len())
        || (!evidence["executed_rules_sha256"].is_null()
            && evidence["executed_rules_sha256"] != digest(executed.join("\n").as_bytes()))
    {
        return None;
    }
    if let Some(short) = drc["rules"].as_object() {
        for (rule, n) in short {
            if *entries.get(rule.as_str())? != Some(n.as_u64()?) {
                return None;
            }
        }
    }
    let mut rows: Vec<_> = entries
        .into_iter()
        .filter_map(|(name, n)| {
            let count = n.filter(|&count| count > 0)?;
            Some(WaiverRule {
                name: name.to_owned(),
                count,
                selected: false,
            })
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.count));
    Some(rows)
}

impl Waivers {
    fn selected(&self) -> usize {
        self.rules.iter().filter(|row| row.selected).count()
    }

    fn show(&mut self, ui: &mut egui::Ui, locator: &mut crate::locator::Locator) -> bool {
        let count = self.selected();
        egui::CollapsingHeader::new("Waiver candidates")
            .id_salt(("waivers", &self.result_hash, self.stage))
            .show(ui, |ui| self.rows(ui, locator, count));
        self.selected() != count
    }

    fn rows(&mut self, ui: &mut egui::Ui, locator: &mut crate::locator::Locator, count: usize) {
        if self.rules.is_empty() {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
                "Rule table could not be verified. Review the DRC report.",
            );
            return;
        }
        let label = if self.stage == "checked" {
            "Input"
        } else {
            "Candidate"
        };
        ui.label(format!(
            "{label} · {} rules with DRC results",
            self.rules.len()
        ));
        ui.small(
            "Pending review only. Selecting a rule never approves a waiver or changes DRC results.",
        );
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{count} selected"));
            if count == 0 {
                self.selected_only = false;
                return;
            }
            ui.checkbox(&mut self.selected_only, "Selected only");
            if ui.small_button("Clear selection").clicked() {
                self.selected_only = false;
                for row in &mut self.rules {
                    row.selected = false;
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Search rule names")
                .desired_width(f32::INFINITY),
        );
        let query = self.filter.trim().to_ascii_lowercase();
        let indices: Vec<_> = self
            .rules
            .iter()
            .enumerate()
            .filter(|(_, row)| !self.selected_only || row.selected)
            .filter(|(_, row)| query.is_empty() || row.name.to_ascii_lowercase().contains(&query))
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            ui.small("No matching rules.");
            return;
        }
        egui::ScrollArea::both()
            .id_salt("waiver-rules")
            .max_height(146.)
            .show_rows(
                ui,
                ui.spacing().interact_size.y,
                indices.len(),
                |ui, range| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    for &i in &indices[range] {
                        let row = &mut self.rules[i];
                        ui.horizontal(|ui| {
                            ui.checkbox(
                                &mut row.selected,
                                format!("{}   × {}", row.name, row.count),
                            );
                            if locator.can_locate(&row.name)
                                && ui.link("Locate").on_hover_text(locator.hint()).clicked()
                            {
                                locator.request(row.name.clone());
                            }
                        });
                    }
                },
            );
    }

    fn export(&self, summary: &Value, notes: &str) -> Result<Vec<Value>, String> {
        if self.selected() == 0 {
            return Ok(vec![]);
        }
        if notes.trim().is_empty() {
            return Err("Add a reason for the selected candidates in review notes.".into());
        }
        if digest(&run_bytes(&self.result_file)?) != self.result_hash {
            return Err("Run changed. Reopen the run before proposing waivers.".into());
        }
        let stage = &summary[self.stage];
        let report_hash = stage["report_sha256"]["drc.summary"]
            .as_str()
            .ok_or("Missing DRC hash.")?;
        let path = self
            .result_file
            .with_file_name(self.stage)
            .join("drc.summary");
        read_checked(local_file(&path)?, Some(report_hash))?;
        Ok(self.rules.iter().filter(|r| r.selected).map(|r| json!({
            "state":"PENDING", "applied":false, "run_id":summary["run_id"], "stage":self.stage,
            "rule":r.name, "count":r.count, "layout_sha256":stage["layout_sha256"],
            "report_sha256":report_hash, "result_sha256":self.result_hash
        })).collect())
    }
}

#[derive(Default)]
pub(super) struct Review {
    pub open: bool,
    pub(super) locator: crate::locator::Locator,
    run: Option<Run>,
    reports: [Option<Report>; 2],
    decision: Option<&'static str>,
    notes: String,
    message: String,
}

impl Review {
    fn report_row(&mut self, ui: &mut egui::Ui, index: usize, kind: &str) {
        if self.run.is_some() {
            if let Some(report) = &self.reports[index] {
                report.show(ui, &format!("Latest {kind}"), true);
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, kind);
            ui.colored_label(theme::palette(ui).warn, "尚未关联结果");
            if ui.button("打开报告…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title(format!("打开 {kind} 文本报告"))
                    .pick_file()
            {
                self.decision = None;
                self.message.clear();
                self.reports[index] = Report::load(&path)
                    .map_err(|e| self.message = e.into())
                    .ok();
            }
            if self.reports[index].is_some() && ui.button("移除").clicked() {
                self.reports[index] = None;
                self.decision = None;
                self.message.clear();
            }
        });
        if let Some(report) = &self.reports[index] {
            ui.colored_label(
                crate::theme::color(ui, MUTED),
                format!("{} · 报告与当前设计的关联尚未核实", report.name),
            );
            report.show(ui, kind, true);
        }
    }
}

impl App {
    pub(super) fn compare_run(&mut self, path: &Path) {
        self.review.open = true;
        if let Some(c) = self
            .review
            .run
            .as_mut()
            .and_then(|run| run.comparison.as_mut())
        {
            self.review.message.clear();
            c.start(path.to_owned());
        } else if self.review.message.is_empty() {
            self.review.message =
                "Open the exact GDS and its completed full-chip DRC run before comparing.".into();
        }
    }

    pub(super) fn open_run(&mut self, path: &Path) {
        self.review = self.load_run(path).unwrap_or_else(|message| Review {
            open: true,
            message: message.into(),
            ..Review::default()
        });
    }
    fn load_run(&self, path: &Path) -> Result<Review, &'static str> {
        let raw = run_bytes(path)?;
        let data: Value =
            serde_json::from_str(&read_text(raw.as_slice())?).map_err(|_| "Invalid run JSON.")?;
        if matches!(
            data["outcome"].as_str(),
            Some("PREFLIGHT_ONLY" | "SUBMITTED" | "RUNNING" | "QUEUED" | "BLOCKED")
        ) {
            return Err("No final verification reports. Open the completed run.");
        }
        if data["schema"] != "siliconforge.signoff.v1" || data["release_allowed"] != false {
            return Err("Unsupported run schema or release claim.");
        }
        if !data["derived_from_sha256"].is_null() {
            let original = run_bytes(&path.with_file_name("result.json"))?;
            if data["derived_from_sha256"] != digest(&original) {
                return Err("Original result changed since the offline report was prepared.");
            }
            let initial: Value =
                serde_json::from_slice(&original).map_err(|_| "Invalid original run.")?;
            if initial["run_id"] != data["run_id"]
                || initial["cell"] != data["cell"]
                || ["layout_sha256", "report_sha256", "drc", "lvs"]
                    .iter()
                    .any(|k| initial["checked"][*k] != data["checked"][*k])
            {
                return Err("Offline report is bound to a different run.");
            }
        }
        let cell = run_label(&data["cell"])?;
        if !self
            .editor
            .document()
            .layout()
            .cells
            .contains_key(&sf_core::CellId(cell.into()))
        {
            return Err("The report cell is absent from this library.");
        }
        if self.dirty {
            return Err("Save or undo the current edits before opening a run.");
        }
        let encoded = digest(&self.saved);
        let mut matched = Vec::new();
        for (label, hash) in [
            ("input", &data["checked"]["layout_sha256"]),
            ("candidate", &data["recheck"]["layout_sha256"]),
            ("normalized reference", &data["baseline"]["layout_sha256"]),
            ("PDK reference", &data["kit"]["reference_sha256"]),
        ] {
            if let Some(hash) = hash.as_str() {
                if self.source_sha256.as_deref() == Some(hash) {
                    matched.push(label.to_string());
                } else if encoded == hash {
                    matched.push(format!("{label} (encoded)"));
                }
            }
        }
        if (data["scope"] == "full_chip" || data["scope"] == "hierarchical_block")
            && (data["checked"]["layout_sha256"] != data["kit"]["reference_sha256"]
                || self.source_sha256.as_deref() != data["checked"]["layout_sha256"].as_str())
        {
            return Err("This run needs the exact checked GDS.");
        }
        if matched.is_empty() {
            return Err(
                "GDS SHA-256 mismatch. Open the input, candidate or reference from this run.",
            );
        }
        let mut summary = json!({"association":"SHA256_MATCH","origin":"UNVERIFIED","cell":cell,
            "matched_layouts":matched.join(" / "),"encoded_sha256":encoded,"source_sha256":self.source_sha256,
            "run_id":run_label(&data["run_id"])?,"outcome":run_label(&data["outcome"])?,
            "checked":stage_summary(&data["checked"])?});
        if data["scope"] == "hierarchical_block" {
            summary["scope"] = data["scope"].clone();
            if let Some(bias) = data["bias"].as_str() {
                summary["bias"] = json!(bias);
            }
            if let Some(rails) = data["external_voltage_assumptions"].as_object()
                && rails.len() <= 8
                && rails.iter().all(|(k, v)| k.len() <= 64 && v.is_number())
            {
                summary["external_voltage_assumptions"] = json!(rails);
            }
            if let Some(unit) = data["kit"]["dbu_m"].as_f64()
                && (!unit.is_finite()
                    || unit <= 0.
                    || (unit / self.editor.document().dbu_m() - 1.).abs() > 1e-9)
            {
                return Err("Module GDS unit mismatch.");
            }
        }
        let dir = path.parent().ok_or("Missing run directory.")?;
        let baseline = if data["baseline"].is_null() {
            None
        } else {
            summary["baseline"] = stage_summary(&data["baseline"])?;
            Some(Report::pair(&dir.join("baseline"), &summary["baseline"])?)
        };
        let checked = dir.join("checked");
        let (before, reports) = if data["recheck"].is_null() {
            let load = |kind: &str, filename: &str| {
                (summary["checked"][kind]["status"] != "NOT_RUN")
                    .then(|| Report::bound(&checked, &summary["checked"], filename))
                    .transpose()
            };
            let reports = [load("drc", "drc.summary")?, load("lvs", "lvs.report")?];
            if reports.iter().all(Option::is_none) {
                return Err("No completed checks in this run.");
            }
            (None, reports)
        } else {
            summary["recheck"] = stage_summary(&data["recheck"])?;
            (
                Some(Report::pair(&checked, &summary["checked"])?),
                Report::pair(&dir.join("recheck"), &summary["recheck"])?.map(Some),
            )
        };
        let mut locator = crate::locator::Locator::default();
        for name in ["checked", "baseline", "recheck"] {
            if !data[name].is_null() {
                summary[name]["erc"] = erc_view(&dir.join(name), &data[name], cell);
            }
        }
        let (stage, folder) = if data["recheck"].is_null() {
            (&data["checked"], checked)
        } else {
            (&data["recheck"], dir.join("recheck"))
        };
        // Prefer the exact file over an equivalent encoding. If several rounds
        // use those same bytes, present the latest applicable DRC stage.
        let find_stage = |hash: &str| {
            ["recheck", "checked"]
                .into_iter()
                .find(|&name| data[name]["layout_sha256"] == hash)
        };
        let active = self
            .source_sha256
            .as_deref()
            .and_then(find_stage)
            .or_else(|| {
                if data["scope"] != "full_chip" && data["scope"] != "hierarchical_block" {
                    find_stage(&encoded)
                } else {
                    None
                }
            });
        let matches = active
            == Some(if data["recheck"].is_null() {
                "checked"
            } else {
                "recheck"
            });
        let waivers = active.and_then(|name| {
            let drc = &data[name]["drc"];
            if cell != self.cell.0 || drc["status"] != "FAIL" {
                return None;
            }
            let report = if name == "checked"
                && let Some(initial) = &before
            {
                &initial[0]
            } else {
                reports[0].as_ref()?
            };
            Some(Waivers {
                stage: name,
                result_file: path.to_owned(),
                result_hash: digest(&raw),
                rules: waiver_rules(report, cell, drc).unwrap_or_default(),
                filter: String::new(),
                selected_only: false,
            })
        });
        if matches
            && cell == self.cell.0
            && stage["drc"]["status"] == "FAIL"
            && let Some(count) = stage["drc"]["count"].as_u64()
        {
            if let Some(hash) = stage["report_sha256"]["drc.results"].as_str() {
                locator = crate::locator::Locator::load(
                    folder.join("drc.results"),
                    hash.to_owned(),
                    cell.to_owned(),
                    count,
                );
                if data["scope"] == "hierarchical_block"
                    && let Some(units) = stage["drc"]["evidence"]["rdb_units_per_um"].as_u64()
                    && let Some(w) = &waivers
                {
                    locator.expect_module(
                        units,
                        w.rules.iter().map(|r| (r.name.clone(), r.count)).collect(),
                    );
                }
            } else if active == Some("checked")
                && let Some(w) = &waivers
            {
                locator = preview::load(dir, &data, w)
                    .unwrap_or_else(crate::locator::Locator::unavailable);
            }
        }
        Ok(Review {
            locator,
            open: true,
            run: Some(Run {
                waivers,
                comparison: if matches && cell == self.cell.0 {
                    comparison::Comparison::for_run(path, &raw, &data)
                } else {
                    None
                },
                summary,
                before,
                baseline,
            }),
            reports,
            ..Review::default()
        })
    }
    fn review_record(&self) -> Result<Value, String> {
        let decision = self.review.decision.ok_or("Select a decision first.")?;
        let candidates = if let Some(run) = &self.review.run
            && let Some(w) = &run.waivers
        {
            if w.selected() > 0 && (self.dirty || run.summary["cell"] != self.cell.0) {
                return Err("The open layout changed. Reopen the matching run.".into());
            }
            w.export(&run.summary, &self.review.notes)?
        } else {
            vec![]
        };
        let doc = self.editor.document();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Clock unavailable.")?
            .as_secs();
        Ok(json!({
            "schema":"siliconforge.human-review.v1", "timestamp_unix_s":now,
            "file":self.name, "library":doc.name(), "cell":self.cell.0, "unsaved_changes":self.dirty,
            "cell_summary":sf_ai::summary(doc,&self.cell)?,
            "verification":{"drc":"NOT_RUN","lvs":"NOT_RUN"},
            "external_run":self.review.run.as_ref().map(|r|&r.summary),
            "waiver_candidates": candidates,
            "external_reports":{"drc":self.review.reports[0].as_ref().map(Report::reference),
                                "lvs":self.review.reports[1].as_ref().map(Report::reference)},
            "decision":decision,"notes":self.review.notes,"release_allowed":false
        }))
    }
    fn export_review(&self, path: &Path) -> Result<(), String> {
        let data = format!("{:#}\n", self.review_record()?);
        let mut file = File::create_new(path).map_err(|_| "Choose a new, writable file.")?;
        file.write_all(data.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|_| "Failed to write the review file.".into())
    }
    pub(super) fn review_window(&mut self, ctx: &egui::Context) {
        let mut open = self.review.open;
        if !open {
            return;
        }
        theme::tool_window(ctx, "Human review", "人工复核")
            .open(&mut open)
            .default_size([
                640.,
                if self.review.run.is_some() {
                    530.
                } else {
                    380.
                },
            ])
            .vscroll(true)
            .show(ctx, |ui| self.review_contents(ui));
        self.review.open &= open;
    }

    fn review_contents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, self.editor.document().name());
            ui.colored_label(theme::palette(ui).muted, "/");
            let cell = ui.colored_label(crate::theme::color(ui, ACCENT), &self.cell.0);
            theme::active_line(ui, cell.rect.expand2(egui::vec2(0., 3.)));
        });
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(theme::palette(ui).muted, &self.name);
            if self.dirty {
                ui.colored_label(theme::palette(ui).warn, "有未保存的修改");
            }
        });
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            if ui.button("工艺库与物理验证…").clicked() {
                self.pdk.open = true;
                self.review.open = false;
            }
            if ui.add(theme::primary(ui, "打开运行记录…")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Agent 运行记录", &["json"])
                    .pick_file()
            {
                self.open_run(&path);
            }
            if self.review.run.is_some() && ui.button("关闭记录").clicked() {
                self.review = Review {
                    open: true,
                    ..Review::default()
                };
            }
        });
        ui.small("可在工艺库中运行检查。手动导入的文本报告限 1 MiB，经核验的运行报告限 64 MiB。");
        if self.review.run.is_none()
            && let Some(path) = self.matching_checks(ui)
        {
            self.open_run(&path);
        }
        let mut selected = 0;
        if let Some(run) = &mut self.review.run {
            self.review.locator.launcher(ui);
            run.show(ui, &mut self.review.locator);
            if let Some(comparison) = &mut run.comparison {
                comparison.show(ui, &mut self.review.locator);
            }
            if let Some(w) = &mut run.waivers {
                if w.show(ui, &mut self.review.locator) {
                    self.review.message.clear();
                }
                selected = w.selected();
            }
            if self.review.locator.visible() {
                self.review.open = false;
            }
            if run.summary["cell"] != self.cell.0 {
                ui.colored_label(
                    crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
                    "这份运行记录对应同一设计库中的另一个单元。",
                );
            }
        }
        ui.separator();
        if self.review.run.is_none() {
            theme::section(ui, "本地报告");
        }
        self.review.report_row(ui, 0, "DRC");
        self.review.report_row(ui, 1, "LVS");
        ui.separator();
        theme::section(ui, "复核决定");
        ui.label("这里只记录下一步操作，签核与发布仍受限。");
        if selected > 0 {
            ui.colored_label(
                crate::theme::color(ui, egui::Color32::LIGHT_YELLOW),
                format!("待复核的豁免候选共 {selected} 项，请在下方填写原因。尚未应用任何豁免。"),
            );
        }
        ui.horizontal_wrapped(|ui| {
            for (label, code) in [
                ("同意下一轮检查", "APPROVE_NEXT_CHECK"),
                ("要求修改", "REQUEST_CHANGES"),
            ] {
                if ui
                    .radio_value(&mut self.review.decision, Some(code), label)
                    .changed()
                {
                    self.review.message.clear();
                }
            }
        });
        if ui
            .add(
                egui::TextEdit::multiline(&mut self.review.notes)
                    .char_limit(4096)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .hint_text(if selected > 0 {
                        "请填写豁免候选的理由（必填）"
                    } else {
                        "复核备注（可选）"
                    }),
            )
            .changed()
        {
            self.review.message.clear();
        }
        if ui
            .add_enabled(
                self.review.decision.is_some()
                    && (selected == 0 || !self.review.notes.trim().is_empty()),
                egui::Button::new("导出复核记录…"),
            )
            .on_disabled_hover_text("请选择复核决定。如有豁免候选，还需填写理由。")
            .clicked()
            && let Some(mut path) = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .set_file_name("human-review.json")
                .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("json");
            }
            self.review.message = match self.export_review(&path) {
                Ok(()) => "复核记录已导出到本机。".into(),
                Err(e) => e,
            };
        }
        if !self.review.message.is_empty() {
            ui.label(&self.review.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "read-only ERC verification of an explicitly selected completed run"]
    fn verify_local_erc() {
        let path = PathBuf::from(std::env::var_os("SF_ERC_RUN").unwrap());
        let data: Value =
            serde_json::from_slice(&run_bytes(&path.join("result.json")).unwrap()).unwrap();
        let view = erc_view(
            &path.join("checked"),
            &data["checked"],
            data["cell"].as_str().unwrap(),
        );
        println!(
            "ERC status={} count={} blocks={} reason={}",
            view["status"],
            view["count"],
            view["rules"].as_object().map_or(0, |r| r.len()),
            view["reason"]
        );
        assert_eq!(view["status"], std::env::var("SF_ERC_EXPECT").unwrap());
    }

    #[test]
    fn erc_review_rechecks_original_bytes_and_complete_scope() {
        let path = fixture("erc");
        let summary = "--- QUERY DATABASE = test TOP CELL = DEMO\n--- TOTAL RULECHECKS EXECUTED = 1\n--- TOTAL RESULTS GENERATED = 0 (0)\n--- ERC RESULTS DATABASE FILE = erc.db (ASCII)\n";
        let log = format!(
            "#DEFINE ERCCHECK YES\nLAYOUT PRIMARY \"DEMO\"\nERC MAXIMUM RESULTS ALL\nCALIBRE HIERARCHICAL ERC\nCALIBRE HIERARCHICAL ERC completed.\nERC PATHCHK completed.\n{summary}{summary}--- GRAND TOTAL TEST\n"
        );
        let report = "LAYOUT NAME: test ('DEMO')\nCALIBRE VERSION: v1\n";
        let db = "DEMO 1000\nCHECK.A\n0 0 0\n";
        let context = [
            ("lvs.log", log.as_str()),
            ("lvs.report", report),
            ("lvs.report.ext", report),
        ];
        let mut hashes = json!({});
        for (file, content) in context {
            fs::write(path.join(file), content).unwrap();
            hashes[file] = json!(digest(content.as_bytes()));
        }
        fs::write(path.join("erc.db"), db).unwrap();
        let fingerprint = digest(b"CHECK.A");
        let mut stage = json!({"report_sha256":hashes,
            "lvs":{"exit_code":0,"tool_version":"v1","status":"PASS",
                "evidence":{"layout_primary":"DEMO","source_primary":"DEMO"}},
            "erc":{"count":0,"status":"PASS","exit_code":0,"rules":{"CHECK.A":0},
                "evidence":{"primary":"DEMO","rdb_units_per_um":1000,"checks_complete":true,
                    "checks_executed":1,"expanded_count":0,"executed_rules_sha256":fingerprint,
                    "expected_rules_sha256":fingerprint,"context_sha256":hashes,
                    "database_sha256":digest(db.as_bytes())}}});
        stage["report_sha256"]["erc.db"] = json!(digest(db.as_bytes()));
        let read = |s: &Value| erc_view(&path, s, "DEMO");
        assert_eq!(read(&stage)["status"], "PASS");
        let mut old = stage.clone();
        old.as_object_mut().unwrap().remove("erc");
        assert_eq!(read(&old)["status"], "UNKNOWN");
        let mut missing = stage.clone();
        missing["erc"]["evidence"]["expected_rules_sha256"] = json!(digest(b"OTHER"));
        assert_eq!(recorded_erc_status(&missing), "UNKNOWN");
        assert_eq!(read(&missing)["status"], "UNKNOWN");
        for (file, diagnosis, verdict) in [
            ("lvs.report", "Different numbers of nets.", "PASS"),
            (
                "lvs.report",
                "Different numbers of nets (see below).",
                "PASS",
            ),
            ("lvs.report", "Connectivity errors.", "PASS"),
            (
                "lvs.report",
                "Connectivity errors. PATHCHK aborted.",
                "UNKNOWN",
            ),
            ("lvs.report.ext", "Connectivity errors.", "UNKNOWN"),
        ] {
            let changed = format!("{report}  Error:    {diagnosis}\n");
            fs::write(path.join(file), &changed).unwrap();
            let mut disagreement = stage.clone();
            disagreement["lvs"]["status"] = json!("FAIL");
            let sha = json!(digest(changed.as_bytes()));
            disagreement["report_sha256"][file] = sha.clone();
            disagreement["erc"]["evidence"]["context_sha256"][file] = sha;
            assert_eq!(read(&disagreement)["status"], verdict);
            disagreement["lvs"]["status"] = json!("PASS");
            assert_eq!(read(&disagreement)["status"], "UNKNOWN");
            fs::write(path.join(file), report).unwrap();
        }
        for (file, original) in context.into_iter().chain([("erc.db", db)]) {
            let changed = format!("{original}ERROR IN PATHCHK\n");
            fs::write(path.join(file), &changed).unwrap();
            assert_eq!(read(&stage)["status"], "UNKNOWN");
            let mut pinned = stage.clone();
            let sha = json!(digest(changed.as_bytes()));
            pinned["report_sha256"][file] = sha.clone();
            pinned["erc"]["evidence"]["context_sha256"][file] = sha;
            assert_eq!(read(&pinned)["status"], "UNKNOWN");
            fs::write(path.join(file), original).unwrap();
        }
        assert_eq!(read(&stage)["status"], "PASS");
        for file in ["lvs.log", "erc.db", "lvs.report", "lvs.report.ext"] {
            fs::remove_file(path.join(file)).unwrap();
        }
        assert_eq!(read(&stage)["status"], "UNKNOWN");
        fs::remove_dir(path).unwrap();
    }

    #[test]
    #[ignore = "requires an explicitly selected private Calibre run"]
    fn verify_local_run() {
        let path =
            std::path::PathBuf::from(std::env::var_os("SF_REVIEW_RUN").expect("set SF_REVIEW_RUN"));
        let (dir, result) = if path.is_file() {
            (path.parent().unwrap().to_owned(), path)
        } else {
            (path.clone(), path.join("result.json"))
        };
        let data: Value = serde_json::from_slice(&run_bytes(&result).unwrap()).unwrap();
        let mut app = App::demo();
        for name in ["input.gds", "candidate.gds", "reference.gds"] {
            if name != "input.gds" && !dir.join(name).is_file() {
                continue;
            }
            app.load(dir.join(name));
            app.open_run(&result);
            assert!(
                app.review.open && app.review.run.is_some(),
                "{}",
                app.review.message
            );
            let run = app.review.run.as_ref().unwrap();
            assert_eq!(run.summary["association"], "SHA256_MATCH");
            if module_erc::selected(&data["checked"]) {
                let checked = &run.summary["checked"];
                assert!(
                    matches!(checked["erc"]["status"].as_str(), Some("PASS" | "FAIL")),
                    "{}",
                    checked["erc"]["reason"]
                );
                assert_eq!(checked["erc"]["status"], data["checked"]["erc"]["status"]);
                assert_eq!(checked["erc"]["count"], data["checked"]["erc"]["count"]);
                println!(
                    "Module {} · ERC {} ({})",
                    data["run_id"], checked["erc"]["status"], checked["erc"]["count"]
                );
            }
            if let Some(w) = &run.waivers {
                assert_eq!(w.selected(), 0);
                assert!(!w.rules.is_empty());
                assert_eq!(
                    w.rules.iter().map(|r| r.count).sum::<u64>(),
                    run.summary[w.stage]["drc"]["count"].as_u64().unwrap()
                );
                println!("{} waiver review rows", w.rules.len());
            }
            assert!(app.review.decision.is_none());
            assert!(app.review_record().is_err());
            if data["scope"] == "hierarchical_block"
                && data["checked"]["drc"]["status"] == "FAIL"
                && dir.join("checked/drc.results").is_file()
            {
                let ctx = egui::Context::default();
                let start = std::time::Instant::now();
                while !app.review.locator.available() {
                    assert!(
                        start.elapsed().as_secs() < 10,
                        "Full module markers not available"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    app.marker_panel(&ctx);
                }
                let rows = &app
                    .review
                    .run
                    .as_ref()
                    .unwrap()
                    .waivers
                    .as_ref()
                    .unwrap()
                    .rules;
                assert!(rows.iter().all(|r| app.review.locator.can_locate(&r.name)));
                let rule = rows[0].name.clone();
                let evidence: Value =
                    serde_json::from_slice(&fs::read(dir.join("checked/evidence.json")).unwrap())
                        .unwrap();
                let bbox = &evidence["drc"]["violations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["rule"] == rule)
                    .unwrap()["bbox_dbu"];
                let scale = evidence["drc"]["evidence"]["rdb_units_per_um"]
                    .as_f64()
                    .unwrap()
                    * app.um();
                app.review.locator.request(rule);
                app.review.open = false;
                let _ = ctx.run(Default::default(), |ctx| app.marker_panel(ctx));
                let r = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
                let camera = app.review.locator.focus(r, app.um()).unwrap();
                for i in 0..2 {
                    let expected =
                        (bbox[i].as_f64().unwrap() + bbox[i + 2].as_f64().unwrap()) / (2. * scale);
                    assert!((camera.center[i] - expected).abs() < 1e-8);
                }
                println!(
                    "All nonempty rule links available. First marker camera checked against RDB / GDS ratio {scale}"
                );
            }
            if name == "input.gds"
                && dir.join("preview/index.json").is_file()
                && !dir.join("checked/drc.results").exists()
            {
                let ctx = egui::Context::default();
                let start = std::time::Instant::now();
                while !app.review.locator.available() {
                    assert!(start.elapsed().as_secs() < 30, "Sample not available");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    app.marker_panel(&ctx);
                }
                assert!(app.review.locator.hint().starts_with("Sample only"));
                let rows = &app
                    .review
                    .run
                    .as_ref()
                    .unwrap()
                    .waivers
                    .as_ref()
                    .unwrap()
                    .rules;
                assert!(rows.iter().all(|r| app.review.locator.can_locate(&r.name)));
                app.review.locator.request(rows[0].name.clone());
                app.review.open = false;
                let _ = ctx.run(Default::default(), |ctx| app.marker_panel(ctx));
                let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
                let camera = app.review.locator.focus(viewport, app.um()).unwrap();
                assert!(camera.center.into_iter().all(f64::is_finite));
                println!("Sample-only links verified against all nonempty rules");
            }
        }
    }
    pub(super) fn fixture(name: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sf-report-{name}-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    pub(super) fn test_summary() -> &'static str {
        "=== CALIBRE::DRC-H SUMMARY REPORT\nCalibre Version: demo\nLayout Primary Cell: ARRAY_CORE\n\
        --- RULECHECK RESULTS STATISTICS\n---\n\
        RULECHECK Z.NEAR ... TOTAL Result Count = 5 (15)\n\
        RULECHECK A.MIN ... TOTAL Result Count = 2 (4)\n\
        RULECHECK OK ... TOTAL Result Count = 0 (0)\n\
        RULECHECK OMIT ... NOT EXECUTED\n\
        --- RULECHECK RESULTS STATISTICS (BY CELL)\n---\n\
        CELL ARRAY_CORE ... TOTAL Result Count = 7 (19)\n\
        RULECHECK Z.NEAR ... TOTAL Result Count = 5 (15)\n\
        RULECHECK A.MIN ... TOTAL Result Count = 2 (4)\n\
        --- SUMMARY\n---\nTOTAL Original Layer Geometries: 40 (60)\n\
        TOTAL DRC RuleChecks Executed: 3\nTOTAL DRC Results Generated: 7 (19)\n"
    }

    pub(super) fn test_stage(hash: &str) -> Value {
        json!({"layout_sha256":hash,
               "report_sha256":{"drc.summary":digest(test_summary().as_bytes()), "lvs.report": digest(b"fixture")},
               "lvs":{"status":"PASS","count":0},
               "drc":{"status":"FAIL","count":7,"exit_code":0,"rules":{"Z.NEAR":5},
                      "evidence":{"checks_executed":3,"checks_not_executed":1,
                                  "executed_rules_sha256":digest(b"A.MIN\nOK\nZ.NEAR")}}})
    }

    #[test]
    fn waiver_table_uses_hierarchical_counts_and_rejects_inconsistent_reports() {
        let drc = &test_stage("fixture")["drc"];
        let parse = |text: &str, status: &Value| {
            let report = Report {
                name: "drc.summary".into(),
                lines: text.lines().map(String::from).collect(),
            };
            waiver_rules(&report, "ARRAY_CORE", status)
        };
        let rows = parse(test_summary(), drc).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "Z.NEAR");
        assert_eq!(rows[0].count, 5);
        assert_eq!(rows[1].name, "A.MIN");
        assert_eq!(rows[1].count, 2);
        assert!(!rows.iter().any(|r| r.selected));
        for (from, to) in [
            ("ARRAY_CORE", "OTHER"),
            ("A.MIN", "Z.NEAR"),
            ("A.MIN", "MOVED"),
            ("(15)", "(10)"),
            ("Generated: 7", "Generated: 6"),
            ("Executed: 3", "Executed: 4"),
            ("= 5 (15)", "= 18446744073709551615 (18446744073709551615)"),
        ] {
            assert!(parse(&test_summary().replacen(from, to, 1), drc).is_none());
        }
        let mut stale = drc.clone();
        stale["rules"]["Z.NEAR"] = json!(4);
        assert!(parse(test_summary(), &stale).is_none());
        stale = drc.clone();
        stale["status"] = json!("UNKNOWN");
        assert!(parse(test_summary(), &stale).is_none());
    }

    #[test]
    fn waiver_click_and_search_work_in_a_narrow_panel() {
        let mut w = Waivers {
            stage: "checked",
            result_file: PathBuf::new(),
            result_hash: digest(b"example"),
            rules: vec![
                WaiverRule {
                    name: "LONG".repeat(50),
                    count: 11,
                    selected: false,
                },
                WaiverRule {
                    name: "B.MIN".into(),
                    count: 2,
                    selected: false,
                },
            ],
            filter: String::new(),
            selected_only: false,
        };
        let ctx = egui::Context::default();
        let mut locator = crate::locator::Locator::default();
        let mut render = |w: &mut Waivers, events| {
            let size = egui::vec2(238., 500.);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let frame = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    w.rows(ui, &mut locator, w.selected());
                    assert!(ui.min_rect().width() <= size.x);
                });
            });
            frame.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with("B.MIN") => {
                    Some(t.pos + egui::vec2(3., 5.))
                }
                _ => None,
            })
        };
        let pos = render(&mut w, vec![]).expect("Visible checkbox");
        for pressed in [true, false] {
            render(
                &mut w,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(w.selected(), 1);
        assert!(w.rules[1].selected);
        w.selected_only = true;
        w.filter = "long".into();
        assert!(render(&mut w, vec![]).is_none());
        w.filter = "b.min".into();
        assert!(render(&mut w, vec![]).is_some());
        assert_eq!(w.selected(), 1);
    }

    #[test]
    fn waiver_proposals_require_notes_and_stay_bound_to_the_open_gds() {
        let dir = fixture("waiver");
        let path = dir.join("result.json");
        let export = dir.join("review.json");
        let mut app = App::demo();
        let current = app.source_sha256.clone().unwrap();
        let other = digest(b"different");
        let mut data = json!({"schema":"siliconforge.signoff.v1", "scope":"hierarchical_block", "mode":"both",
            "run_id":"sf-demo", "outcome":"CHECKED", "release_allowed":false, "cell":app.cell.0,
            "kit":{"reference_sha256":current}, "checked":test_stage(&current)});
        for stage in ["checked", "recheck"] {
            let folder = dir.join(stage);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("drc.summary"), test_summary()).unwrap();
            fs::write(folder.join("lvs.report"), "fixture").unwrap();
        }
        fs::write(&path, data.to_string()).unwrap();
        app.open_run(&path);
        app.review.decision = Some("APPROVE_NEXT_CHECK");
        assert_eq!(app.review_record().unwrap()["waiver_candidates"], json!([]));
        let w = app.review.run.as_mut().unwrap().waivers.as_mut().unwrap();
        assert_eq!(w.stage, "checked");
        w.rules[1].selected = true;
        app.review.notes = "  ".into();
        assert!(app.export_review(&export).is_err());
        assert!(!export.exists());
        app.review.notes = "Evaluate local exception.".into();
        app.export_review(&export).unwrap();
        let record: Value = serde_json::from_slice(&fs::read(&export).unwrap()).unwrap();
        assert_eq!(
            record["waiver_candidates"],
            json!([{
            "stage":"checked","rule":"A.MIN","count":2,"run_id":"sf-demo","state":"PENDING",
            "applied":false,"layout_sha256":current,"report_sha256":digest(test_summary().as_bytes()),
            "result_sha256":digest(data.to_string().as_bytes())}])
        );
        assert_eq!(record["external_run"]["checked"]["drc"]["count"], 7);
        assert_eq!(record["external_run"]["checked"]["drc"]["status"], "FAIL");
        assert_eq!(record["notes"], "Evaluate local exception.");
        assert_eq!(record["release_allowed"], false);
        assert!(!record.to_string().contains("RULECHECK"));
        let original = dir.join("checked").join("drc.summary");
        fs::write(&original, "changed").unwrap();
        assert!(app.review_record().is_err());
        fs::write(&original, test_summary()).unwrap();
        data["scope"] = json!("cell");
        data["recheck"] = test_stage(&other);
        fs::write(&path, data.to_string()).unwrap();
        assert!(app.review_record().is_err());
        app.open_run(&path);
        let w = app.review.run.as_ref().unwrap().waivers.as_ref().unwrap();
        assert_eq!(w.stage, "checked");
        assert_eq!(w.selected(), 0);
        assert!(app.review.notes.is_empty());
        data["checked"] = test_stage(&other);
        data["recheck"] = test_stage(&current);
        fs::write(&path, data.to_string()).unwrap();
        app.open_run(&path);
        let w = app.review.run.as_mut().unwrap().waivers.as_mut().unwrap();
        assert_eq!(w.stage, "recheck");
        w.rules[0].selected = true;
        app.review.notes = "Review this candidate.".into();
        app.review.decision = Some("REQUEST_CHANGES");
        let record = app.review_record().unwrap();
        assert_eq!(record["waiver_candidates"][0]["stage"], "recheck");
        assert_eq!(record["waiver_candidates"][0]["layout_sha256"], current);
        app.changed();
        assert!(app.review.run.is_none() && app.review.notes.is_empty());
        app.open_run(&path);
        app.focus(sf_core::CellId("CUT".into()));
        assert!(app.review.run.is_none());
        fs::remove_file(export).unwrap();
        fs::remove_file(path).unwrap();
        for stage in ["checked", "recheck"] {
            let folder = dir.join(stage);
            fs::remove_file(folder.join("drc.summary")).unwrap();
            fs::remove_file(folder.join("lvs.report")).unwrap();
            fs::remove_dir(folder).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn comparison_belongs_to_the_exact_completed_full_chip_run() {
        let dir = fixture("compare");
        let path = dir.join("result.json");
        let checked = dir.join("checked");
        fs::create_dir(&checked).unwrap();
        fs::write(checked.join("drc.summary"), "summary").unwrap();
        let mut app = App::demo();
        let mut data = json!({"schema":"siliconforge.signoff.v1", "scope":"full_chip", "mode":"drc",
            "run_id":"sf-open", "outcome":"CHECKED", "release_allowed":false, "cell":app.cell.0,
            "kit":{"reference_sha256":app.source_sha256},
            "checked":{"layout_sha256":app.source_sha256,
                "report_sha256":{"drc.summary":digest(b"summary"),"drc.job.json":digest(b"job")},
                "drc":{"status":"FAIL", "count":1, "exit_code":0, "evidence":{"checks_executed":2}},
                "lvs":{"status":"NOT_RUN","count":null}}});
        fs::write(&path, data.to_string()).unwrap();
        app.open_run(&path);
        assert!(app.review.run.as_ref().unwrap().comparison.is_some());
        app.changed();
        assert!(app.review.run.is_none());
        data["outcome"] = json!("INCONCLUSIVE");
        fs::write(&path, data.to_string()).unwrap();
        app.open_run(&path);
        assert!(app.review.run.as_ref().unwrap().comparison.is_none());
        data["outcome"] = json!("CHECKED");
        data["checked"]["layout_sha256"] = json!(digest(b"other"));
        fs::write(&path, data.to_string()).unwrap();
        app.open_run(&path);
        assert!(app.review.run.is_none());
        fs::remove_file(path).unwrap();
        fs::remove_file(checked.join("drc.summary")).unwrap();
        fs::remove_dir(checked).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn import_run_keeps_before_and_after_external_and_resets_on_edit() {
        let dir = fixture("rounds");
        let path = dir.join("run.json");
        let mut app = App::demo();
        let mut data = json!({"schema":"siliconforge.signoff.v1","cell":"ARRAY_CORE",
            "run_id":"run-1","outcome":"CHECKED","release_allowed":false,
            "checked":{"drc":{"status":"FAIL","count":9,"path":"../../ignore"},"lvs":{"status":"FAIL","count":1}}});
        let hashes = |stage: &str| {
            let hash = digest(format!("private-{stage}").as_bytes());
            json!({"drc.summary":hash,"lvs.report":hash})
        };
        data["checked"]["layout_sha256"] = json!(digest(&app.saved));
        data["checked"]["report_sha256"] = hashes("checked");
        for stage in ["checked", "recheck", "baseline"] {
            fs::create_dir(dir.join(stage)).unwrap();
            for file in ["drc.summary", "lvs.report"] {
                fs::write(dir.join(stage).join(file), format!("private-{stage}")).unwrap();
            }
        }
        fs::write(&path, data.to_string()).unwrap();
        let first = app.load_run(&path).unwrap();
        assert!(first.run.unwrap().before.is_none());
        app.dirty = true;
        assert!(app.load_run(&path).is_err());
        app.dirty = false;
        let mut stale = data.clone();
        stale["checked"]["layout_sha256"] = json!(digest(b"different version"));
        fs::write(&path, stale.to_string()).unwrap();
        assert!(app.load_run(&path).is_err());
        stale["kit"]["reference_sha256"] = json!(app.source_sha256);
        fs::write(&path, stale.to_string()).unwrap();
        assert_eq!(
            app.load_run(&path).unwrap().run.unwrap().summary["matched_layouts"],
            "PDK reference"
        );
        let mut only = data.clone();
        only["checked"]["lvs"] = json!({"status":"NOT_RUN","count":null});
        fs::write(&path, only.to_string()).unwrap();
        let partial = app.load_run(&path).unwrap();
        assert!(partial.reports[0].is_some() && partial.reports[1].is_none());
        assert_eq!(
            first.reports[0].as_ref().unwrap().lines[0],
            "private-checked"
        );
        data["recheck"] =
            json!({"drc":{"status":"FAIL","count":8},"lvs":{"status":"PASS","count":0}});
        data["checked"]["layout_sha256"] = json!(digest(b"before"));
        data["recheck"]["layout_sha256"] = json!(digest(&app.saved));
        data["recheck"]["report_sha256"] = hashes("recheck");
        data["baseline"] = data["recheck"].clone();
        data["baseline"]["report_sha256"] = hashes("baseline");
        data["outcome"] = json!("BASELINE_RESTORED");
        fs::write(&path, data.to_string()).unwrap();
        app.review = app.load_run(&path).unwrap();
        assert_eq!(
            app.review.run.as_ref().unwrap().before.as_ref().unwrap()[1].lines[0],
            "private-checked"
        );
        assert_eq!(
            app.review.reports[1].as_ref().unwrap().lines[0],
            "private-recheck"
        );
        app.review.decision = Some("APPROVE_NEXT_CHECK");
        let record = app.review_record().unwrap();
        assert_eq!(record["external_run"]["recheck"]["drc"]["count"], 8);
        assert!(
            record["external_run"]["matched_layouts"]
                .as_str()
                .unwrap()
                .contains("candidate")
        );
        assert!(
            record["external_run"]["matched_layouts"]
                .as_str()
                .unwrap()
                .contains("normalized reference")
        );
        assert_eq!(record["verification"]["lvs"], "NOT_RUN");
        assert_eq!(record["release_allowed"], false);
        assert!(!record.to_string().contains("private-"));
        assert!(!record.to_string().contains("ignore"));
        app.changed();
        assert!(app.review.run.is_none());
        for (key, val) in [
            ("cell", json!("MISSING")),
            ("release_allowed", json!(true)),
            ("schema", json!("wrong")),
        ] {
            let mut bad = data.clone();
            bad[key] = val;
            fs::write(&path, bad.to_string()).unwrap();
            assert!(app.load_run(&path).is_err());
        }
        fs::write(&path, data.to_string()).unwrap();
        for stage in ["checked", "recheck", "baseline"] {
            let file = dir.join(stage).join("lvs.report");
            fs::write(&file, format!("private-{stage}\n")).unwrap();
            assert!(app.load_run(&path).is_err());
            fs::write(&file, format!("private-{stage}")).unwrap();
        }
        fs::remove_file(path).unwrap();
        for stage in ["checked", "recheck", "baseline"] {
            for file in ["drc.summary", "lvs.report"] {
                fs::remove_file(dir.join(stage).join(file)).unwrap();
            }
            fs::remove_dir(dir.join(stage)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn refuse_linked_reports_and_stage_directories() {
        let dir = fixture("links");
        let plain = dir.join("plain");
        fs::write(&plain, "report").unwrap();
        assert!(local_file(&dir.join("..").join(dir.file_name().unwrap()).join("plain")).is_err());
        #[cfg(unix)]
        {
            let link = dir.join("report-link");
            let linked_dir = dir.join("checked");
            std::os::unix::fs::symlink(&plain, &link).unwrap();
            std::os::unix::fs::symlink(&dir, &linked_dir).unwrap();
            assert!(local_file(&link).is_err());
            assert!(local_file(&linked_dir.join("plain")).is_err());
            fs::remove_file(link).unwrap();
            fs::remove_file(linked_dir).unwrap();
        }
        fs::remove_file(plain).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn report_reader_limits_utf8_and_rejects_binary() {
        assert_eq!(read_text("\u{feff}报告\n".as_bytes()).unwrap(), "报告\n");
        assert!(read_text(&b"Bad\0report"[..]).is_err());
        assert!(read_text(&[255u8][..]).is_err());
        assert!(read_text(vec![b'x'; LIMIT + 1].as_slice()).is_err());
    }

    #[test]
    fn human_choice_never_grants_signoff_and_edits_clear_review() {
        let mut app = App::demo();
        assert!(app.review_record().is_err());
        app.review.reports[0] = Some(Report {
            name: "report.txt".into(),
            lines: vec!["PRIVATE_BODY_PASS".into()],
        });
        app.review.decision = Some("APPROVE_NEXT_CHECK");
        let data = app.review_record().unwrap();
        assert_eq!(data["external_reports"]["drc"]["association"], "UNVERIFIED");
        assert_eq!(data["verification"]["drc"], "NOT_RUN");
        assert_eq!(data["release_allowed"], false);
        assert!(!data.to_string().contains("PRIVATE_BODY_PASS"));
        app.changed();
        assert!(app.review.decision.is_none() && app.review.reports[0].is_none());
    }

    #[test]
    fn export_requires_new_file_and_changing_cell_clears_decision() {
        let path = std::env::temp_dir().join(format!("sf-review-{}.json", std::process::id()));
        let mut app = App::demo();
        app.review.decision = Some("REQUEST_CHANGES");
        app.export_review(&path).unwrap();
        app.review.decision = Some("APPROVE_NEXT_CHECK");
        assert!(app.export_review(&path).is_err());
        let data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(data["decision"], "REQUEST_CHANGES");
        assert_eq!(data["cell"], "ARRAY_CORE");
        app.focus(sf_core::CellId("CUT".into()));
        assert!(app.review_record().is_err());
    }
}
