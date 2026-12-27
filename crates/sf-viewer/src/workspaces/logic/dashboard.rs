//! The verification page and source tools share active jobs and evidence.
//! Cross probing only uses the loaded RTL and hash-bound GDS snapshots.
use super::*;
use crate::theme;
use serde_json::json;

pub(in crate::workspaces) enum Location {
    Rtl(usize, usize),
    Layout(String),
}

pub(in crate::workspaces) fn range(text: &str, line: usize, col: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (i, row) in text.split_inclusive('\n').enumerate() {
        if i + 1 == line {
            let len = row.trim_end_matches(['\r', '\n']).chars().count();
            if col == 0 || col > len + 1 {
                return None;
            }
            let a = start + col - 1;
            let count = row
                .chars()
                .skip(col - 1)
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .count();
            return Some((a, (a + count.max(1)).min(start + len)));
        }
        start += row.chars().count();
    }
    None
}
impl Location {
    pub(in crate::workspaces) fn action(
        self,
        outline: &mut Option<(usize, usize)>,
        text: &str,
    ) -> Action {
        match self {
            Self::Rtl(line, col) => {
                *outline = range(text, line, col);
                Action::JumpRtl
            }
            Self::Layout(target) => Action::JumpLayout(target),
        }
    }
}

fn load_file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > 16 << 20 {
        return Err("无法读取验证记录".into());
    }
    fs::read(path).map_err(|e| e.to_string())
}

fn physical_bound(r: &Results) -> bool {
    r.physical_error.is_none() && !r.layout_pin.is_empty() && !r.checked_pin.is_empty()
}

fn physical_label(r: &Results, key: &str) -> &'static str {
    let item = &r.physical[key];
    if r.physical_error.is_some() {
        return "未采信";
    }
    if item.is_null() {
        return "未记录";
    }
    if !physical_bound(r) {
        return "未绑定";
    }
    match (item.as_str(), r.physical[format!("{key}_count")].as_u64()) {
        (Some("PASS"), Some(0)) => "PASS",
        (Some("FAIL"), Some(1..)) => "FAIL",
        _ => "待核对",
    }
}

const DIFFERENT_GDS: &str = "受检 GDS 与填充前时序版图不同";

fn physical_notice(r: &Results) -> Option<&'static str> {
    if r.physical_error.is_some() || r.physical.is_null() {
        None
    } else if !physical_bound(r) {
        Some("缺少版图摘要，无法确认受检 GDS。")
    } else if r.checked_pin != r.layout_pin {
        Some(DIFFERENT_GDS)
    } else {
        None
    }
}

fn suite_matches(v: &Value, results: &Results) -> bool {
    use sf_agent::verification::{logic_status, physical_status};
    let b = &v["binding"];
    results.revision >= 5
        && v["stage"] == "suite"
        && b["timing_head"] == results.heads[5]
        && b["layout_sha256"] == results.layout_pin
        && v["timing_scope"] == "pre_fill_routing"
        && v["timing_status"] == results.timing["status"]
        && v["timing"]["binding"] == results.timing["binding"]
        && (b["checked_sha256"].is_null() || b["checked_sha256"] == results.checked_pin)
        && (v["logic_status"] != "PASS" || logic_status(&v["checks"]) == "PASS")
        && (v["physical_status"] != "PASS"
            || (physical_bound(results)
                && b["checked_sha256"] == results.checked_pin
                && physical_status(&results.physical) == "PASS"
                && v["verification"] == results.physical))
        && (v["status"] != "CHECKS_PASSED"
            || (v["logic_status"] == "PASS"
                && v["timing_status"] == "PASS"
                && v["physical_status"] == "PASS"
                && results.checked_pin == results.layout_pin
                && results.physical["stack_confirmed"] == true
                && results.physical["checks_not_executed"] == 0
                && v["review_reasons"].as_array().is_some_and(Vec::is_empty)))
}

pub(in crate::workspaces) fn receipt(
    folder: &Path,
    results: &Results,
    inputs: &Inputs,
) -> Result<Value, String> {
    if folder.is_symlink() {
        return Err("验证记录目录不能是链接".into());
    }
    let manifest = load_file(&folder.join("manifest.json"))?;
    let v: Value = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    let b = &v["binding"];
    if results.revision < 3
        || b["stage_head"] != results.heads[3]
        || b["project_sha256"] != inputs.sha
        || b["rtl_sha256"] != digest(inputs.rtl.as_bytes())
        || v["release_allowed"] != false
        || v["top"] != results.synth["top"]
    {
        return Err("报告与当前工程不匹配".into());
    }
    let expected = match v["schema"].as_str() {
        Some("siliconforge.verification-suite.v1") if suite_matches(&v, results) => &[
            "testbench",
            "four-rtl",
            "equiv-synth",
            "four-gate",
            "equiv-route",
            "simulate-sdf",
        ][..],
        Some("siliconforge.repair-run.v1") if v["stage"] == "repair" => &["diagnosis"][..],
        _ => return Err("记录类型或时序版本不匹配".into()),
    };
    for &op in expected {
        let child = folder.join(op);
        let bytes = load_file(&child.join("manifest.json"))?;
        if child.is_symlink() || v["files"][format!("{op}/manifest.json")] != digest(&bytes) {
            return Err("子报告摘要不匹配".into());
        }
        let report: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if report["release_allowed"] != false
            || report["binding"]["rtl_sha256"] != b["rtl_sha256"]
            || report["top"] != v["top"]
        {
            return Err("子报告输入发生变化".into());
        }
        if op == "diagnosis" {
            if report["findings"] != v["findings"]
                || report["binding"] != v["binding"]
                || report["before_status"] != v["before_status"]
                || report["after_status"] != v["after_status"]
                || (v["status"] == "REVERIFIED"
                    && (v["restream"]["layout_sha256"] != results.layout_pin
                        || report["status"] != "REPAIRED"
                        || v["restream"]["reference_gds_match"] != true
                        || v["restream"]["timing_status"] != "PASS"))
            {
                return Err("修复结果不一致".into());
            }
        } else if report["status"] != v["checks"][op]["status"]
            || report["findings"] != v["checks"][op]["findings"]
            || v["checks"][op]
                .as_object()
                .is_none_or(|obj| obj.iter().any(|(key, val)| report.get(key) != Some(val)))
            || (matches!(op, "four-gate" | "equiv-synth")
                && report["binding"]["stage_head"] != results.heads[1])
            || (matches!(op, "simulate-sdf" | "equiv-route")
                && report["binding"]["stage_head"] != results.heads[3])
            || (op == "simulate-sdf" && report["binding"]["timing_head"] != results.heads[5])
            || (matches!(op, "four-rtl" | "four-gate" | "simulate-sdf")
                && report["binding"]["vectors_sha256"] != b["replay_vectors_sha256"])
            || (op == "testbench" && report["files"]["vectors.json"] != b["replay_vectors_sha256"])
        {
            return Err("各阶段汇总不一致".into());
        }
    }
    Ok(v)
}

pub(super) fn repair_controls(
    ui: &mut Ui,
    s: &mut Settings,
    queue: &mut std::collections::VecDeque<Check>,
    rev: usize,
    dirty: bool,
) {
    const MODES: [&str; 4] = [
        "对照可信设计库",
        "注入门型替换",
        "注入输出互换",
        "注入过孔缺失",
    ];
    egui::ComboBox::from_id_salt("fault")
        .selected_text(MODES[s.fault])
        .show_ui(ui, |ui| {
            for (n, label) in MODES.iter().enumerate() {
                ui.selectable_value(&mut s.fault, n, *label);
            }
        });
    if s.fault == 0
        && ui
            .button(
                s.reference
                    .as_deref()
                    .and_then(Path::file_name)
                    .and_then(|f| f.to_str())
                    .unwrap_or("选择参考 DB…"),
            )
            .clicked()
        && let Some(dir) = rfd::FileDialog::new()
            .set_title("选择同源已知正确的设计库")
            .pick_folder()
    {
        s.reference = Some(dir);
    }
    if ui
        .add_enabled(
            Repair.available(rev, dirty) && (s.fault != 0 || s.reference.is_some()),
            egui::Button::new(Repair.label()),
        )
        .on_disabled_hover_text(if dirty {
            "请先保存草稿并重新实现，或放弃草稿修改。"
        } else if rev < Repair.rev() {
            "修复需要至少完成布线的设计库。"
        } else if s.fault == 0 && s.reference.is_none() {
            "请先选择同源的可信设计库，再进行对照修复。"
        } else {
            "请等待当前任务完成。"
        })
        .on_hover_text(
            "独立目录生成故障或读取差异，修复后重跑等价、GDS 和可用的 STA。不会覆盖现有工程。",
        )
        .clicked()
    {
        queue.push_back(Repair);
    }
}
pub(super) fn status_color(ui: &Ui, label: &str) -> Color32 {
    let p = crate::theme::palette(ui);
    match label {
        "PASS" | "EQUIVALENT" | "CHECKS_PASSED" | "REVERIFIED" | "REPAIRED" => p.good,
        "FAIL" | "FAILED" | "TIMING_FAILED" | "DIFFERENT" | "ERROR" => p.bad,
        "INCONCLUSIVE" | "REVIEW_REQUIRED" | "INCOMPLETE" => p.warn,
        "GENERATED" | "SIMULATED" => p.accent,
        _ => p.muted,
    }
}

fn status(ui: &mut Ui, name: &str, v: &Value) {
    status_text(ui, name, v.as_str().unwrap_or("未运行"));
}

fn status_text(ui: &mut Ui, name: &str, label: &str) {
    let mut line = egui::text::LayoutJob::default();
    let font = egui::TextStyle::Body.resolve(ui.style());
    line.append(
        &format!("{name}  "),
        0.,
        egui::TextFormat::simple(font, crate::theme::palette(ui).muted),
    );
    line.append(
        label,
        0.,
        egui::TextFormat::simple(
            egui::TextStyle::Monospace.resolve(ui.style()),
            status_color(ui, label),
        ),
    );
    ui.label(line);
}

// Keep a stable link label and give keyboard and pointer users copy feedback.
pub(super) fn copy_path(ui: &mut Ui, label: &str, file: &Path) {
    let id = ui.id().with(file);
    let now = ui.input(|i| i.time);
    let copied = ui
        .data(|d| d.get_temp::<f64>(id))
        .is_some_and(|t| now - t < 1.4);
    let hint = format!("复制路径  ·  {}", file.display());
    let response = ui
        .link(
            RichText::new(if copied { "已复制" } else { label })
                .small()
                .underline(),
        )
        .on_hover_text(hint);
    if response.clicked() {
        ui.ctx().copy_text(file.display().to_string());
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint();
    } else if copied {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
}

pub(super) fn overview(ui: &mut Ui, d: &Loaded, location: &mut Option<Location>, dirty: bool) {
    let r = &d.results;
    let palette = crate::theme::palette(ui);
    ui.add_space(2.);
    egui::Frame::NONE
        .fill(theme::tool_surface(ui))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().max(0.));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                status(ui, "布线后 STA", &r.timing["status"]);
                if let Some(ref p) = r.postfill {
                    status(ui, "填充后 STA", &p.timing["status"]);
                }
                ui.separator();
                for (key, name) in [("drc", "DRC"), ("lvs", "LVS"), ("erc", "ERC")] {
                    status_text(ui, name, physical_label(r, key));
                }
                if r.physical_error.is_none()
                    && let Some(n) = r.physical["checks_not_executed"].as_u64()
                {
                    ui.separator();
                    ui.colored_label(
                        if n > 0 { palette.warn } else { palette.muted },
                        format!("未执行规则 {n} 项"),
                    )
                    .on_hover_text("未执行的规则不计入通过范围。独立提取与人工审批仍需另行确认。");
                }
            });
            if let Some(message) = physical_notice(r) {
                ui.colored_label(palette.warn, message);
            }
        });
    if let Some(error) = &r.physical_error {
        ui.colored_label(palette.bad, format!("物理验证记录未采信  {error}"));
    }
    if let Some(error) = &r.postfill_error {
        ui.colored_label(palette.bad, error);
    }
    for (dir, record) in &r.receipts {
        ui.push_id(dir, |ui| match record {
            Ok(report) => {
                ui.add_space(4.);
                ui.horizontal_wrapped(|ui| {
                    theme::section(ui, title(report));
                    let verdict = report["status"].as_str().unwrap_or("未运行");
                    ui.label(
                        RichText::new(verdict)
                            .monospace()
                            .color(status_color(ui, verdict)),
                    );
                    ui.separator();
                    ui.colored_label(palette.muted, RichText::new("本地历史").small());
                    copy_path(ui, "复制报告路径", &dir.join("manifest.json"));
                });
                if !dirty {
                    evidence(ui, report, dir, d, location);
                }
            }
            Err(e) => {
                ui.colored_label(palette.bad, format!("未采信本地记录  {e}"));
            }
        });
    }
}

fn title(report: &Value) -> &'static str {
    match report["injection"].as_str() {
        Some("swap-outputs") => "输出互换",
        Some("missing-via") => "过孔缺失",
        Some("wrong-gate") => "门型替换",
        _ if report["stage"] == "repair" => "参考修复",
        _ => "联合验证",
    }
}
const CHECKS: [(&str, &str); 6] = [
    ("testbench", "测试台"),
    ("four-rtl", "四态 RTL"),
    ("equiv-synth", "综合等价"),
    ("four-gate", "四态门级"),
    ("equiv-route", "布线等价"),
    ("simulate-sdf", "SDF 反标"),
];

fn amount(n: &Value) -> String {
    n.as_u64()
        .map(|i| i.to_string())
        .unwrap_or_else(|| "—".into())
}

// Fixed column partitions avoid the one-frame jitter of a measuring grid.
// The center columns grow with the workspace. Evidence actions keep their width.
fn partition(width: f32) -> [f32; 5] {
    let tool = (width * 0.18).clamp(154., 230.);
    let remaining = (width - tool).max(0.);
    let label = (remaining * 0.19).max(85.);
    let result = (remaining * 0.23).max(112.);
    let count = (remaining * 0.23).max(98.);
    [
        label,
        result,
        count,
        (remaining - label - result - count).max(0.),
        tool,
    ]
}

fn column(ui: &mut Ui, w: f32, content: impl FnOnce(&mut Ui)) {
    let size = egui::vec2(w, 27.);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing.x = 8.;
            content(ui);
        },
    );
}

fn metric(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate())
        .on_hover_text(text);
}

fn ledger(ui: &mut Ui, checks: &Value, path: &Path) {
    let p = theme::palette(ui);
    let w = (ui.available_width() - 16.).max(0.);
    let widths = partition(w);
    let narrow = w < 586.;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let band = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 0));
        let divider = |ui: &Ui, r: egui::Rect| {
            ui.painter().hline(
                r.x_range(),
                r.bottom() - 0.5,
                egui::Stroke::new(1.0_f32, p.border),
            );
        };
        if !narrow {
            let head = band.fill(theme::tool_surface(ui)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    // Count rows with reports, never successful verdicts.
                    column(ui, widths[0], |ui| {
                        ui.colored_label(p.muted, RichText::new("检查项").small());
                        let count = CHECKS
                            .iter()
                            .filter(|(op, _)| !checks[*op].is_null())
                            .count();
                        theme::count_badge(ui, count)
                            .on_hover_text("此报告列出的检查项总数，包含未通过的检查");
                    });
                    for (width, label) in
                        widths[1..]
                            .iter()
                            .zip(["结论", "验证范围", "异常统计", "复制路径"])
                    {
                        column(ui, *width, |ui| {
                            ui.colored_label(p.muted, RichText::new(label).small());
                        });
                    }
                })
            });
            divider(ui, head.response.rect);
        }
        for (op, label) in CHECKS {
            let item = &checks[op];
            if item.is_null() {
                continue;
            }
            let state = item["status"].as_str().unwrap_or("未运行");
            let verdict = RichText::new(state)
                .monospace()
                .color(status_color(ui, state));
            let scope = if op == "testbench" {
                format!("{} 周期", amount(&item["cycles"]))
            } else if op.starts_with("equiv") {
                format!(
                    "{} / {} 位",
                    amount(&item["proved"]),
                    amount(&item["comparisons"])
                )
            } else {
                format!("{} 次比较", amount(&item["comparisons"]))
            };
            let mut flags = Vec::new();
            let mut error = false;
            for (key, name) in [
                ("mismatches", "差异"),
                ("unknown_samples", "X/Z"),
                ("timing_violations", "时序违规"),
            ] {
                if let Some(n) = item[key].as_u64() {
                    flags.push(format!("{name} {n}"));
                    error |= n > 0;
                }
            }
            let details = if flags.is_empty() {
                "—".into()
            } else {
                flags.join("  ·  ")
            };
            let shade = if error { p.warn } else { p.muted };
            let dir = path.join(op);
            let actions = |ui: &mut Ui| {
                copy_path(ui, "报告路径", &dir.join("manifest.json"));
                if !op.starts_with("equiv") {
                    let extra = if op == "testbench" {
                        "tb.v"
                    } else {
                        "wave.vcd"
                    };
                    copy_path(ui, extra, &dir.join(extra));
                }
            };
            ui.push_id(op, |ui| {
                let row = band.show(ui, |ui| {
                    ui.set_min_width(w);
                    if narrow {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(label);
                            ui.label(verdict);
                            ui.label(scope);
                            ui.colored_label(shade, details);
                            actions(ui);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            column(ui, widths[0], |ui| metric(ui, label, p.text));
                            column(ui, widths[1], |ui| {
                                ui.add(egui::Label::new(verdict).truncate())
                                    .on_hover_text(state);
                            });
                            column(ui, widths[2], |ui| metric(ui, &scope, p.text));
                            column(ui, widths[3], |ui| metric(ui, &details, shade));
                            column(ui, widths[4], actions);
                        });
                    }
                });
                divider(ui, row.response.rect);
            });
        }
    });
}

fn review_message(reasons: &[Value]) -> String {
    reasons
        .iter()
        .map(|reason| match reason.as_str() {
            Some("STACK_UNCONFIRMED") => "工艺栈待确认",
            Some("RULE_COVERAGE_UNCONFIRMED") => "规则覆盖待确认",
            Some("ROUTED_TIMING_DIFFERS_FROM_CHECKED_LAYOUT") => DIFFERENT_GDS,
            _ => "需人工复核",
        })
        .collect::<Vec<_>>()
        .join("  ·  ")
}

pub(super) fn evidence(
    ui: &mut Ui,
    r: &Value,
    path: &Path,
    d: &Loaded,
    location: &mut Option<Location>,
) {
    let checks = &r["checks"];
    if checks.is_object() {
        ui.horizontal_wrapped(|ui| {
            status(ui, "逻辑", &r["logic_status"]);
            status(ui, "填充前 STA", &r["timing_status"]);
            status(ui, "物理", &r["physical_status"]);
            ui.colored_label(crate::theme::palette(ui).muted, "运行时快照");
        });
        if let Some(reasons) = r["review_reasons"].as_array().filter(|a| !a.is_empty()) {
            let p = crate::theme::palette(ui);
            let message = review_message(reasons);
            let notice = egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 3))
                .fill(p.warn.gamma_multiply(0.08))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().max(0.));
                    ui.colored_label(p.warn, format!("待复核    {message}"));
                });
            let rect = notice.response.rect;
            ui.painter().line_segment(
                [rect.left_top(), rect.left_bottom()],
                egui::Stroke::new(2.0_f32, p.warn),
            );
        }
        ledger(ui, checks, path);
        for item in checks.as_object().into_iter().flat_map(|c| c.values()) {
            findings(ui, item, d, location);
            for key in ["first_mismatch", "first_violation"] {
                if !item[key].is_null() {
                    ui.colored_label(crate::theme::color(ui, WARN), item[key].to_string());
                }
            }
        }
    } else {
        if r["stage"] == "repair" {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(crate::theme::palette(ui).muted, "副本");
                status(ui, "修改前", &r["before_status"]);
                status(ui, "修改后", &r["after_status"]);
                status(ui, "STA", &r["restream"]["timing_status"]);
                if r["restream"]["reference_gds_match"] == true {
                    ui.label("GDS 与参考一致");
                }
            });
        }
        findings(ui, r, d, location);
    }
}
impl Checks {
    // A current failed or running job must not silently fall back to older evidence.
    fn checked_report<'a>(
        &'a self,
        r: &'a Results,
        check: Check,
    ) -> Result<Option<&'a Value>, String> {
        if self.active == Some(check) || self.queue.contains(&check) {
            return Err(format!("{}尚未完成。", check.label()));
        }
        if let Some(record) = &self.history[check as usize] {
            let record = record
                .as_ref()
                .map_err(|_| format!("本次{}未完成，请查看验证管理器。", check.label()))?;
            if record.settings_changed(check, &self.settings) {
                return Err(format!("{}设置已更改，请重新运行后查看。", check.label()));
            }
            if check == Suite && !suite_matches(&record.report, r) {
                return Err("本次联合验证与已载入的时序或物理记录不匹配，请刷新工程。".into());
            }
            return Ok(Some(&record.report));
        }
        Ok(if check == Repair {
            r.latest_repair
                .and_then(|idx| r.receipts.get(idx))
                .and_then(|(_, v)| v.as_ref().ok())
        } else {
            r.receipts
                .iter()
                .find_map(|(_, v)| v.as_ref().ok().filter(|v| v["stage"] == "suite"))
        })
    }

    pub(in crate::workspaces) fn verify_summary(&self, r: &Results) -> Result<String, String> {
        let suite = self.checked_report(r, Suite)?;
        if suite.is_none()
            && r.physical.is_null()
            && r.timing.is_null()
            && r.receipts.is_empty()
            && r.physical_error.is_none()
            && r.postfill_error.is_none()
        {
            return Err("当前设计库还没有验证报告。".into());
        }
        let mut lines = vec![];
        if let Some(s) = suite {
            let source = if self.history[Suite as usize].is_some() {
                "本次运行"
            } else {
                "本地历史"
            };
            lines.push(format!(
                "联合验证（{source}）  {}",
                s["status"].as_str().unwrap_or("未记录")
            ));
            if let Some(reasons) = s["review_reasons"].as_array().filter(|a| !a.is_empty()) {
                lines.push(review_message(reasons));
            }
        } else {
            lines.push("未加载有效的联合验证报告。".into());
        }
        let p = &r.physical;
        lines.push(format!(
            "DRC {} · LVS {} · ERC {}",
            physical_label(r, "drc"),
            physical_label(r, "lvs"),
            physical_label(r, "erc")
        ));
        if let Some(error) = &r.physical_error {
            lines.push(format!("物理验证记录未采信  {error}"));
        } else if let Some(n) = p["checks_not_executed"].as_u64() {
            lines.push(format!("{n} 项规则未执行。"));
        }
        if let Some(message) = physical_notice(r)
            && !lines.iter().any(|line| line.contains(message))
        {
            lines.push(message.into());
        }
        if let Some(status) = r.timing["status"].as_str() {
            lines.push(format!("填充前 STA 估算 {status}"));
        }
        if let Some(status) = r
            .postfill
            .as_ref()
            .and_then(|v| v.timing["status"].as_str())
        {
            lines.push(format!("填充后 STA 估算 {status}"));
        }
        if r.postfill_error.is_some() || r.receipts.iter().any(|(_, item)| item.is_err()) {
            lines.push("有未采信的本地记录，请查看验证管理器。".into());
        }
        lines.push("以上来自已载入记录，仍需人工复核。".into());
        Ok(lines.join("\n"))
    }

    pub(in crate::workspaces) fn recent_location(
        &self,
        d: &Loaded,
        layout: bool,
    ) -> Result<Location, String> {
        let report = self
            .checked_report(&d.results, Repair)?
            .ok_or("尚未加载与此设计库匹配的修复记录。")?;
        let row = report["findings"]
            .as_array()
            .and_then(|v| v.first())
            .ok_or("最近一次修复没有可定位的差异。")?;
        if layout {
            Location::layout(row, d).ok_or_else(|| "记录缺少坐标或版图摘要，不能定位版图。".into())
        } else {
            Location::rtl(row, d).ok_or_else(|| "记录未提供有效的 RTL 行列位置。".into())
        }
    }
}

fn finding_name(row: &Value) -> String {
    format!(
        "{}  ·  {}",
        row["net"].as_str().unwrap_or("?"),
        row["instance"].as_str().unwrap_or("—")
    )
}

impl Location {
    fn rtl(row: &Value, d: &Loaded) -> Option<Self> {
        let line = usize::try_from(row["rtl_line"].as_u64()?).ok()?;
        let col = usize::try_from(row["rtl_column"].as_u64().unwrap_or(1)).ok()?;
        range(&d.inputs.rtl, line, col)?;
        Some(Self::Rtl(line, col))
    }
    fn layout(row: &Value, d: &Loaded) -> Option<Self> {
        if crate::digital::database::logic_bounds(row).is_none()
            || row["dbu_per_micron"].as_u64().is_none_or(|n| n == 0)
            || row["dbu_per_micron"] != d.inputs.tech["dbu_per_micron"]
            || d.results.layout_pin.is_empty()
        {
            return None;
        }
        let target = json!({
            "label":finding_name(row),
            "bbox_dbu":row["bbox_dbu"],
            "dbu_per_micron":row["dbu_per_micron"],
            "top":d.results.synth["top"],
            "layout_sha256":d.results.layout_pin,
            "checked_sha256":d.results.checked_pin
        });
        Some(Self::Layout(target.to_string()))
    }
}

fn findings(ui: &mut Ui, r: &Value, d: &Loaded, location: &mut Option<Location>) {
    let Some(rows) = r["findings"].as_array() else {
        return;
    };
    for row in rows.iter().take(16) {
        ui.horizontal_wrapped(|ui| {
            ui.monospace(finding_name(row));
            if let Some(link @ Location::Rtl(n, _)) = Location::rtl(row, d)
                && ui.link(format!("RTL  第 {n} 行")).clicked()
            {
                *location = Some(link);
            }
            if let Some(target) = Location::layout(row, d)
                && ui
                    .link("定位版图")
                    .on_hover_text(row["bbox_dbu"].to_string())
                    .clicked()
            {
                *location = Some(target);
            }
            let kind = match row["confidence"].as_str() {
                Some("master_delta") => "门类型不同",
                Some("connection_delta") => "端口连接改变",
                Some("missing_cut") => "缺少过孔",
                other => other.unwrap_or_default(),
            };
            ui.weak(kind)
                .on_hover_text(row["reason"].as_str().unwrap_or_default());
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_rejects_stale_settings_without_falling_back_to_history() {
        let mut results = Results {
            revision: 5,
            layout_pin: "gds".into(),
            timing: json!({"status":"PASS","binding":{"stage":"pre_fill_routing"}}),
            ..Default::default()
        };
        results.heads[5] = "r5".into();
        let suite = json!({"stage":"suite","status":"INCONCLUSIVE",
            "timing_scope":"pre_fill_routing", "timing_status":"PASS","timing":results.timing,
            "binding":{"timing_head":"r5","layout_sha256":"gds"}});
        results.receipts.push(("suite".into(), Ok(suite.clone())));
        let mut checks = Checks::default();
        assert!(
            checks
                .verify_summary(&results)
                .unwrap()
                .contains("本地历史")
        );
        for (kind, report) in [(Suite, suite), (Repair, json!({"stage":"repair"}))] {
            checks.history[kind as usize] = Some(Ok(Record {
                folder: PathBuf::new(),
                source: None,
                settings: Settings::default(),
                report,
            }));
        }
        assert!(
            checks
                .verify_summary(&results)
                .unwrap()
                .contains("本次运行")
        );
        checks.settings.corner = "other".into();
        assert!(
            checks
                .verify_summary(&results)
                .unwrap_err()
                .contains("设置已更改")
        );
        assert!(checks.checked_report(&results, Repair).is_ok());
        checks.settings.corner.clear();
        checks.settings.fault = 1;
        assert!(checks.checked_report(&results, Repair).is_err());
        assert!(checks.verify_summary(&results).is_ok());
        results.timing["status"] = "FAIL".into();
        assert!(
            checks
                .verify_summary(&results)
                .unwrap_err()
                .contains("不匹配")
        );
    }

    fn passing_suite() -> (Results, Value) {
        let mut results = Results {
            revision: 5,
            layout_pin: "gds".into(),
            checked_pin: "gds".into(),
            timing: json!({"status":"PASS","binding":{"stage":"pre_fill_routing"}}),
            physical: json!({"stack_confirmed":true,"checks_not_executed":0,
                "drc":"PASS","drc_count":0,"lvs":"PASS","lvs_count":0,"erc":"PASS","erc_count":0}),
            ..Default::default()
        };
        results.heads[5] = "r5".into();
        let checks = json!({
            "testbench":{"status":"GENERATED","cycles":32},
            "four-rtl":{"status":"PASS","comparisons":32,"unknown_samples":0,"mismatches":0},
            "equiv-synth":{"status":"EQUIVALENT","comparisons":7,"proved":7},
            "four-gate":{"status":"PASS","comparisons":32,"unknown_samples":0,"mismatches":0},
            "equiv-route":{"status":"EQUIVALENT","comparisons":7,"proved":7},
            "simulate-sdf":{"status":"PASS","comparisons":32,"mismatches":0,
                "timing_violations":0,"coverage_pct":100.0}
        });
        let suite = json!({"stage":"suite","status":"CHECKS_PASSED","logic_status":"PASS","checks":checks,
            "physical_status":"PASS","verification":results.physical, "review_reasons":[],
            "timing_scope":"pre_fill_routing","timing_status":"PASS","timing":results.timing,
            "binding":{"timing_head":"r5","layout_sha256":"gds","checked_sha256":"gds"}});
        (results, suite)
    }

    #[test]
    fn suite_success_must_match_the_loaded_physical_and_timing_snapshots() {
        let (results, suite) = passing_suite();
        assert!(suite_matches(&suite, &results));
        for (pointer, changed) in [
            ("/timing/binding/stage", json!("post_fill_estimate")),
            ("/binding/timing_head", json!("outdated")),
            ("/binding/checked_sha256", json!("other")),
            ("/logic_status", json!("FAIL")),
            ("/review_reasons", json!(["STACK_UNCONFIRMED"])),
        ] {
            let mut edited = suite.clone();
            *edited.pointer_mut(pointer).unwrap() = changed;
            assert!(!suite_matches(&edited, &results), "{pointer}");
        }
    }

    #[test]
    fn evidence_boundary_recompute_logic_pass_from_each_check() {
        let (results, suite) = passing_suite();
        for (pointer, value) in [
            ("/checks/equiv-route/proved", json!(6)),
            ("/checks/simulate-sdf/coverage_pct", json!(99)),
            ("/checks/four-gate/unknown_samples", json!(2)),
            ("/checks/four-rtl/status", json!("FAIL")),
            ("/checks", Value::Null),
        ] {
            let mut changed = suite.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(!suite_matches(&changed, &results), "{pointer}");
        }
    }

    #[test]
    fn evidence_boundary_physical_counts_must_support_pass() {
        for key in ["drc", "lvs", "erc"] {
            for count in [json!(1), Value::Null, json!("0")] {
                let (mut results, mut suite) = passing_suite();
                results.physical[format!("{key}_count")] = count;
                suite["verification"] = results.physical.clone();
                assert!(!suite_matches(&suite, &results));
                let text = Checks::default().verify_summary(&results).unwrap();
                assert!(
                    !text.contains(&format!("{} PASS", key.to_uppercase())),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn evidence_boundary_missing_layout_pins_cannot_claim_success() {
        for missing_checked in [false, true] {
            let (mut results, mut suite) = passing_suite();
            if missing_checked {
                results.checked_pin.clear();
                suite["binding"]["checked_sha256"] = json!("");
            } else {
                results.layout_pin.clear();
                suite["binding"]["layout_sha256"] = json!("");
            }
            suite["status"] = json!("REVIEW_REQUIRED");
            assert!(!suite_matches(&suite, &results));
            let text = Checks::default().verify_summary(&results).unwrap();
            assert!(
                !text.contains("DRC PASS")
                    && !text.contains("LVS PASS")
                    && !text.contains("ERC PASS"),
                "{text}"
            );
        }
        let (mut results, suite) = passing_suite();
        results.physical_error = Some("受检文件摘要已变化".into());
        assert!(!suite_matches(&suite, &results));
        let text = Checks::default().verify_summary(&results).unwrap();
        assert!(
            text.contains("未采信") && text.contains("受检文件摘要已变化"),
            "{text}"
        );
        assert!(
            !text.contains("DRC PASS") && !text.contains("LVS PASS") && !text.contains("ERC PASS"),
            "{text}"
        );
    }

    #[test]
    fn evidence_boundary_distinguish_checked_layout_without_suite() {
        let (mut results, _) = passing_suite();
        results.checked_pin = "different".into();
        results.physical["checks_not_executed"] = json!(17);
        let text = Checks::default().verify_summary(&results).unwrap();
        assert!(
            text.contains("DRC PASS") && text.contains("17 项规则未执行"),
            "{text}"
        );
        assert!(text.contains("受检 GDS 与填充前时序版图不同"), "{text}");
        results.physical["drc"] = json!("FAIL");
        results.physical["drc_count"] = json!(4);
        let text = Checks::default().verify_summary(&results).unwrap();
        assert!(
            text.contains("DRC FAIL") && text.contains("LVS PASS") && text.contains("ERC PASS"),
            "{text}"
        );
    }

    #[test]
    fn table_fits_even_with_long_metrics_and_distinguishes_pending_status() {
        let checks = json!({
            "metadata":{"status":"PASS"},
            "testbench":null,
            "four-rtl":{"status":"SIMULATED","comparisons":100,"unknown_samples":7},
            "equiv-synth":{"status":"EQUIVALENT","proved":1452,"comparisons":1452},
            "simulate-sdf":{"status":"REVIEW_REQUIRED","comparisons":12345678,"mismatches":123456,"timing_violations":101}
        });
        let ctx = egui::Context::default();
        for (width, visuals) in [
            (548., egui::Visuals::dark()),
            (650., egui::Visuals::light()),
            (1220., egui::Visuals::dark()),
        ] {
            ctx.set_visuals(visuals);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 400.),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let max = ui.available_width();
                    let colors = crate::theme::palette(ui);
                    assert_eq!(status_color(ui, "PASS"), colors.good);
                    assert_eq!(status_color(ui, "DIFFERENT"), colors.bad);
                    assert_eq!(status_color(ui, "REVIEW_REQUIRED"), colors.warn);
                    assert_ne!(status_color(ui, "SIMULATED"), colors.good);
                    ledger(ui, &checks, Path::new("report"));
                    assert!(
                        ui.min_rect().width() <= max + 1.,
                        "table overflow at {width}"
                    );
                });
            });
            assert!(!out.shapes.is_empty());
            if width == 650. {
                // The badge includes simulated and pending rows, but no null or metadata rows.
                assert!(
                    out.shapes
                        .iter()
                        .any(|s| matches!(&s.shape, egui::Shape::Text(t)
                    if t.galley.text() == "3"))
                );
            }
        }
    }
    #[test]
    fn unicode_editor_offsets_and_invalid_coordinates() {
        let src = "// 示例\r\nassign foo = d;\n";
        let (a, b) = range(src, 2, 8).unwrap();
        assert_eq!(src.chars().skip(a).take(b - a).collect::<String>(), "foo");
        assert!(range(src, 200, 1).is_none());
        assert!(range(src, 1, 0).is_none());
    }
}
