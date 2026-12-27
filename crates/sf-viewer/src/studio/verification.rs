//! Local verification dashboard. Only an explicit Studio command opens a report.
use super::*;
use crate::theme;
use egui::{Color32, Frame, ScrollArea, Ui};
pub(super) use records::Postfill;
use records::{Listing, Record};
use serde_json::Value;
use std::time::Instant;
mod analysis;
mod records;
#[cfg(test)]
mod tests;

fn progress(ui: &mut Ui, data: &Value) {
    let age = records::now().checked_sub(data["timestamp"].as_u64().unwrap_or_default());
    let log = data["log_age_s"].as_u64();
    ui.add_space(6.);
    let state = data["state"].as_str().unwrap_or_default();
    let receipt = matches!(state, "RECEIPT_READY" | "RECEIPT_ERROR");
    let kind = text(&data["kind"]).to_uppercase();
    match state {
        "PAUSED" => {
            ui.strong(format!(
                "{kind} 采样时已暂停。进度保留在服务器进程中，重启主机可能丢失。"
            ));
        }
        "RECEIPT_READY" => {
            ui.strong(format!(
                "{kind} 阶段已结束，有回执待收取。还需核对最终报告。"
            ));
        }
        "RECEIPT_ERROR" => {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("{kind} 回执或报告异常，请核对退出状态和文件完整性。"),
            );
        }
        "NO_CONTACT" => {
            ui.colored_label(
                colors(ui).1,
                format!("{kind} 采样时未找到匹配的检查进程和有效回执，任务状态未知。"),
            );
        }
        _ => {}
    }
    if let (Some(a), Some(b)) = (data["ops"].as_u64(), data["total"].as_u64()) {
        ui.add(egui::ProgressBar::new(a as f32 / b as f32).text(format!(
            "{}    {} / {}  ops",
            text(&data["kind"]).to_uppercase(),
            count(a),
            count(b)
        )));
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(s) = age {
            ui.label(format!("采样于 {} 前", interval(s)));
        }
        if let Some(s) = data["elapsed_s"].as_u64() {
            ui.label(format!("已用时 {}", interval(s)));
        }
        if let Some(n) = data["rdb_bytes"].as_u64() {
            ui.label(format!("RDB {:.1} MiB", n as f64 / 1048576.));
        }
    });
    if let Some(t) = log {
        ui.label(format!("采样时，检查日志已 {} 未更新", interval(t)));
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(pid) = data["pid"].as_u64() {
            ui.monospace(format!("PID {pid}"));
        }
        if let Some(n) = data["cpu_percent"].as_f64() {
            ui.monospace(format!("平均 CPU {n:.1}%"));
        }
        if let Some(n) = data["rss_kb"].as_u64() {
            ui.monospace(format!("RSS {:.1} MiB", n as f64 / 1024.));
        }
    });
    if data["last_operation"].is_string() {
        ui.label(format!("最后操作   {}", text(&data["last_operation"])));
    }
    if data["host"].is_string() || data["source"].is_string() {
        ui.weak(format!(
            "采样来源   {}  ·  {}",
            text(&data["source"]),
            text(&data["host"])
        ));
    }
    let warn = colors(ui).1;
    match age {
        None => {
            ui.colored_label(warn, "采样时间晚于本机时间，请核对时钟。");
        }
        Some(s) if s > 90 && !receipt && data["source"] == "ssh" => {
            ui.colored_label(
                warn,
                "远端采样已超过 90 秒。请手动更新远端进度，本机定时刷新只读取已保存的记录。",
            );
        }
        Some(s) if s > 90 && !receipt => {
            ui.colored_label(
                warn,
                "心跳超过 90 秒未更新。请核对监控进程和最后采样时间，当前运行状态未知。",
            );
        }
        _ => {}
    }
    if !receipt && !matches!(state, "NO_CONTACT" | "PAUSED") && log.is_some_and(|s| s >= 300) {
        ui.colored_label(
            warn,
            "日志停更超过 5 分钟。请对比检查进程、CPU 和结果文件大小，确认是否仍在计算。",
        );
    }
    ui.weak("操作数仅表示检查进度。没有最终报告，无法判断检查结果。");
}

fn comparable(a: &Record, b: &Record) -> bool {
    let (x, y) = (&a.data, &b.data);
    if !a.final_report()
        || !b.final_report()
        || a.sha == b.sha
        || x["mode"] != y["mode"]
        || x["cell"] != y["cell"]
        || x["scope"] != y["scope"]
    {
        return false;
    }
    let kit = &x["kit"];
    let other = &y["kit"];
    if kit["kit"] != other["kit"]
        || kit["stack"] != other["stack"]
        || kit["deck_versions"] != other["deck_versions"]
        || ["drc", "lvs", "erc"].iter().any(|&k| {
            let a = &x["checked"][k];
            let b = &y["checked"][k];
            a["deck_sha256"] != b["deck_sha256"]
                || a["tool_version"] != b["tool_version"]
                || a["evidence"]["executed_rules_sha256"] != b["evidence"]["executed_rules_sha256"]
        })
    {
        return false;
    }
    let rules = &x["checked"]["drc"]["evidence"]["executed_rules_sha256"];
    let digest = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    (digest(rules) && kit["stack"].is_string() && kit["kit"].is_string())
        || (digest(&kit["profile_sha256"]) && kit["profile_sha256"] == other["profile_sha256"])
}

fn compare(ui: &mut Ui, r: &Record, tasks: &[Record], baseline: &mut Option<PathBuf>) {
    let candidates: Vec<_> = tasks.iter().filter(|t| comparable(r, t)).collect();
    let Some(&first) = candidates.first() else {
        return;
    };
    let current = candidates
        .iter()
        .find(|t| Some(&t.path) == baseline.as_ref())
        .copied()
        .unwrap_or(first);
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.strong("历史比较");
        ui.weak("基线");
        egui::ComboBox::from_id_salt("compare_runs")
            .selected_text(current.id())
            .show_ui(ui, |ui| {
                for other in &candidates {
                    ui.selectable_value(baseline, Some(other.path.clone()), other.id());
                }
            });
    });
    for (k, label) in [("drc", "DRC"), ("lvs", "LVS"), ("erc", "ERC")] {
        if let (Some(a), Some(b)) = (
            current.data["checked"][k]["count"].as_u64(),
            r.data["checked"][k]["count"].as_u64(),
        ) {
            let delta = b as i128 - a as i128;
            let color = if delta < 0 {
                colors(ui).0
            } else if delta > 0 {
                colors(ui).1
            } else {
                ui.visuals().text_color()
            };
            ui.colored_label(
                color,
                format!("{label}    {}  →  {}    ({delta:+})", count(a), count(b)),
            );
        }
    }
    if current.data["kit"]["source_sha256"] != r.data["kit"]["source_sha256"] {
        ui.weak("源网表摘要不同。仅比较报告计数，不能据此判断功能等价。");
    }
    if let (Some(a), Some(b)) = (&current.sta, &r.sta) {
        ui.label(format!("填充前 STA    {a}  →  {b}"));
        if current.post.applies() || r.post.applies() {
            ui.label(format!(
                "填充后 STA    {}  →  {}",
                current.post.label(),
                r.post.label()
            ));
        }
    }
    if let (Some(a), Some(b)) = (
        current.data["checked"]["drc"]["rules"].as_object(),
        r.data["checked"]["drc"]["rules"].as_object(),
    ) {
        let names: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
        let mut changes: Vec<_> = names
            .into_iter()
            .filter_map(|k| {
                let x = a.get(k).and_then(Value::as_u64).unwrap_or_default();
                let y = b.get(k).and_then(Value::as_u64).unwrap_or_default();
                (x != y).then_some((k, x, y))
            })
            .collect();
        if !changes.is_empty() {
            changes.sort_by_key(|(_, x, y)| std::cmp::Reverse(x.abs_diff(*y)));
            ui.collapsing(
                format!("DRC 规则变化  ·  {} 项", changes.len()),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt("drc-delta")
                        .max_height(145.)
                        .show(ui, |ui| {
                            for (name, a, b) in changes.iter().take(256) {
                                ui.monospace(format!("{name}    {} → {}", count(*a), count(*b)));
                            }
                        });
                },
            );
        }
    }
}

fn reports(ui: &mut Ui, r: &Record, rule: &mut String) {
    let checked = &r.data["checked"];
    for (k, title) in [
        ("drc", "DRC 规则与覆盖"),
        ("lvs", "LVS 比对"),
        ("erc", "ERC 规则与覆盖"),
    ] {
        let c = &checked[k];
        if c.is_null() || c["status"] == "NOT_RUN" {
            continue;
        }
        ui.collapsing(title, |ui| {
            let evidence = &c["evidence"];
            ui.label(format!(
                "{}   ·   {}",
                text(&evidence["format"]),
                text(&c["tool_version"])
            ));
            for (key, name) in [
                ("checks_executed", "已执行规则"),
                ("checks_not_executed", "未执行规则"),
                ("located_count", "已定位"),
                ("unlocated_count", "未定位"),
                ("compared_cells", "比对单元数"),
                ("reported_count", "标记数"),
            ] {
                if let Some(n) = evidence[key].as_u64() {
                    ui.label(format!("{name}   {}", count(n)));
                }
            }
            if k == "lvs" {
                ui.label(format!(
                    "版图顶层   {}    原理图顶层   {}",
                    text(&evidence["layout_primary"]),
                    text(&evidence["source_primary"])
                ));
            }
            if let Some(rules) = c["rules"].as_object() {
                let mut rows: Vec<_> = rules
                    .iter()
                    .filter_map(|(key, v)| Some((key, v.as_u64()?)))
                    .filter(|(_, n)| *n > 0)
                    .collect();
                if !rows.is_empty() {
                    rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                    ui.add(egui::TextEdit::singleline(rule).hint_text("筛选有报错的规则"));
                    let query = rule.to_lowercase();
                    ScrollArea::vertical()
                        .max_height(135.)
                        .id_salt(("rules", k))
                        .show(ui, |ui| {
                            for (name, n) in rows
                                .iter()
                                .filter(|(name, _)| name.to_lowercase().contains(&query))
                                .take(256)
                            {
                                ui.monospace(format!("{}    {name}", count(*n)));
                            }
                        });
                }
            }
        });
    }
}

#[derive(Default)]
pub(super) struct Manager {
    local_analysis: analysis::Sidecars,
    added: Vec<PathBuf>,
    focus: Option<PathBuf>,
    owner: Option<(String, Option<PathBuf>)>,
    selected: Option<PathBuf>,
    listing: Listing,
    scan: Option<mpsc::Receiver<Listing>>,
    refreshed: Option<Instant>,
    paused: bool,
    filter: usize,
    search: String,
    baseline: Option<PathBuf>,
    rule: String,
    proof: Proof,
    message: String,
}

#[derive(Default)]
enum Proof {
    #[default]
    Idle,
    Pending(mpsc::Receiver<Result<(), String>>),
    Checked(Result<(), String>),
}

fn colors(ui: &Ui) -> (Color32, Color32) {
    let p = crate::theme::palette(ui);
    (p.good, p.warn)
}

fn state_color(ui: &Ui, state: &str) -> Color32 {
    let p = crate::theme::palette(ui);
    match state {
        "四项通过" | "PASS" => p.good,
        "运行中" | "进度更新" => p.accent,
        "有报错" | "回执异常" | "填充后报告异常" | "FAIL" | "FAILED" => p.bad,
        "未运行" | "未记录" => p.muted,
        _ => p.warn,
    }
}

fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut s = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            s.push(',')
        }
        s.push(c);
    }
    s
}
fn text(v: &Value) -> &str {
    v.as_str()
        .filter(|s| s.len() <= 256 && !s.chars().any(char::is_control))
        .unwrap_or("—")
}
fn interval(s: u64) -> String {
    if s >= 3600 {
        format!("{} h {} min", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}
fn check(v: &Value) -> String {
    match v["status"].as_str() {
        Some("PASS") => "0 · PASS".into(),
        Some("FAIL") => format!("{} · FAIL", count(v["count"].as_u64().unwrap_or_default())),
        Some("NOT_RUN") => "未运行".into(),
        Some(s) => s.into(),
        None => "未记录".into(),
    }
}
fn panel(ui: &Ui) -> Frame {
    Frame::NONE
        .fill(theme::tool_surface(ui))
        .inner_margin(egui::Margin::symmetric(12, 8))
}

impl Manager {
    /// Only expose a recent background scan of the same verified layout.
    /// The home screen must never read or hash GDS files on the UI thread.
    pub(super) fn sta_state(&self, project: &Project) -> Option<&str> {
        if self.refreshed?.elapsed() > Duration::from_secs(90) {
            return None;
        }
        let r = self.listing.tasks.iter().find(|r| {
            r.final_report()
                && r.post.applies()
                && project.review.as_ref().is_none_or(|path| &r.path == path)
                && project
                    .gds_sha256
                    .as_deref()
                    .is_some_and(|hash| r.layout() == Some(hash))
        })?;
        Some(r.post.label())
    }
    // Reload local files after an explicit external status refresh, even when
    // periodic local polling is paused. This method never contacts the host.
    pub(super) fn reload(&mut self) {
        self.scan = None;
        self.refreshed = None;
        self.proof = Proof::Idle;
    }

    fn choose(&mut self, path: Option<PathBuf>) {
        self.selected = path;
        self.proof = Proof::Idle;
        self.baseline = None;
        self.rule.clear();
    }

    fn refresh(&mut self, p: Option<&Project>, items: &[Project], roots: &[PathBuf]) {
        if self.scan.is_some() {
            return;
        }
        let projects: Vec<_> = p.into_iter().chain(items).cloned().collect();
        let dirs: Vec<_> = self.added.iter().chain(roots).cloned().collect();
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        self.message.clear();
        std::thread::spawn(move || {
            let _ = tx.send(records::discover(&projects, &dirs));
        });
    }

    fn poll(&mut self, ui: &Ui, p: Option<&Project>) {
        if let Some(rx) = &self.scan {
            match rx.try_recv() {
                Ok(listing) => {
                    let old = self
                        .selected
                        .as_ref()
                        .and_then(|path| self.listing.tasks.iter().find(|r| &r.path == path));
                    let mut next = old.and_then(|r| {
                        listing.tasks.iter().find(|t| {
                            t.path == r.path
                                || (t.id() == r.id()
                                    && (r.progress() || r.path.parent() == t.path.parent()))
                        })
                    });
                    if let Some(path) = self.focus.take() {
                        next = listing
                            .tasks
                            .iter()
                            .find(|t| t.path.starts_with(&path))
                            .or_else(|| {
                                listing
                                    .tasks
                                    .iter()
                                    .find(|t| t.path.parent() == path.parent())
                            });
                    }
                    if next.is_none()
                        && let Some(p) = p
                    {
                        next = listing
                            .tasks
                            .iter()
                            .find(|t| Some(&t.path) == p.review.as_ref())
                            .or_else(|| listing.tasks.iter().find(|t| t.matches(p)));
                    }
                    let next = next.or_else(|| listing.tasks.first());
                    if old.map(|r| (&r.path, &r.sha)) != next.map(|r| (&r.path, &r.sha)) {
                        self.choose(next.map(|r| r.path.clone()));
                    }
                    self.listing = listing;
                    self.refreshed = Some(Instant::now());
                    self.scan = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.message = "目录读取线程已停止，请重试。".into();
                    self.scan = None;
                    self.refreshed = Some(Instant::now());
                }
                _ => {}
            }
        }
        if let Proof::Pending(rx) = &self.proof {
            match rx.try_recv() {
                Ok(result) => self.proof = Proof::Checked(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.proof = Proof::Checked(Err("校验中断".into()))
                }
                _ => {}
            }
        }
        if self.scan.is_some() || matches!(self.proof, Proof::Pending(_)) {
            ui.ctx().request_repaint_after(Duration::from_millis(125));
        } else if !self.paused {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        p: Option<&Project>,
        items: &[Project],
        roots: &[PathBuf],
    ) -> Option<Command> {
        let mut cmd = None;
        let owner = p.map(|p| (p.id.clone(), p.gds.clone()));
        if owner != self.owner {
            self.owner = owner;
            self.choose(None);
            self.refreshed = None;
            self.scan = None;
            self.search.clear();
            self.filter = 0;
        }
        self.poll(ui, p);
        let mut refresh = self
            .refreshed
            .is_none_or(|t| !self.paused && t.elapsed() >= Duration::from_secs(15));
        ui.add_space(4.);
        let palette = theme::palette(ui);
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, "物理验证与本地分析");
            egui::ComboBox::from_id_salt("verification_project")
                .width((ui.available_width() - 12.).clamp(125., 300.))
                .truncate()
                .selected_text(p.map_or("选择最近工程", |p| p.title.as_str()))
                .show_ui(ui, |ui| {
                    for (i, q) in items.iter().enumerate() {
                        if ui
                            .selectable_label(p.is_some_and(|p| p.id == q.id), &q.title)
                            .clicked()
                        {
                            cmd = Some(Command::Recent(i, false));
                        }
                    }
                })
                .response
                .on_hover_text(p.map_or("选择最近工程", |p| p.title.as_str()));
            if let Some(status) = p.and_then(|project| self.sta_state(project)) {
                ui.label("填充后 STA");
                ui.colored_label(state_color(ui, status), status);
            }
        });
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            for (label, tool) in [
                ("加载 PDK / 运行检查", Tool::Pdk),
                ("打开复核与 DRC 定位", Tool::Review),
                ("查看 RTL 验证与修复记录", Tool::RtlFlow),
                ("打开版图编辑器", Tool::Layout),
            ] {
                if ui.button(label).clicked() {
                    cmd = Some(Command::Launch(tool));
                }
            }
        });
        self.local_analysis.show(ui, p, refresh);
        ui.add_space(7.);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, "本机任务");
            // Do not present a zero count as evidence while the first scan is pending.
            if self.refreshed.is_some() && self.message.is_empty() {
                theme::count_badge(ui, self.listing.tasks.len())
                    .on_hover_text("最近一次读取的本机任务总数，包含筛选隐藏的记录");
            }
            ui.separator();
            let mut picked = None;
            if ui.button("添加目录…").clicked() {
                picked = rfd::FileDialog::new()
                    .set_title("选择验证任务目录，最多扫描三层")
                    .pick_folder();
            }
            if ui.button("导入记录…").clicked() {
                picked = rfd::FileDialog::new()
                    .add_filter("result / progress / history", &["json"])
                    .pick_file();
            }
            if let Some(path) = picked {
                self.focus = Some(path.clone());
                self.filter = 0;
                self.search.clear();
                self.added.retain(|p| p != &path);
                self.added.insert(0, path);
                self.added.truncate(16);
                self.choose(None);
                self.scan = None;
                refresh = true;
            }
            if ui
                .add_enabled(self.scan.is_none(), egui::Button::new("刷新本机记录"))
                .on_disabled_hover_text("正在读取本机报告，完成后可再次刷新。")
                .clicked()
            {
                refresh = true;
                self.reload();
            }
            let mut auto = !self.paused;
            ui.checkbox(&mut auto, "每 15 秒刷新本机记录");
            self.paused = !auto;
            if self.scan.is_some() {
                ui.spinner();
                ui.colored_label(palette.muted, "正在读取本机报告…");
            } else if let Some(t) = self.refreshed {
                ui.weak(format!("{} 前读取", interval(t.elapsed().as_secs())));
            }
        });
        if refresh {
            self.refresh(p, items, roots);
            ui.ctx().request_repaint_after(Duration::from_millis(125));
        }
        if !self.message.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.message);
        }
        if !self.added.is_empty() || !roots.is_empty() || !self.listing.warnings.is_empty() {
            ui.collapsing(
                format!(
                    "监控目录与记录    ·    {} 条提示",
                    self.listing.warnings.len()
                ),
                |ui| {
                    for path in self.added.iter().chain(roots) {
                        ui.label(path.display().to_string());
                    }
                    if !self.added.is_empty() && ui.button("移除本次导入的路径").clicked()
                    {
                        self.added.clear();
                        self.scan = None;
                        self.refreshed = None;
                        self.choose(None);
                    }
                    for e in self.listing.warnings.iter().take(12) {
                        ui.colored_label(colors(ui).1, e);
                    }
                },
            );
        }
        ui.add_space(6.);
        let width = ui.available_width();
        if width >= 805. {
            let left = (width * 0.31).clamp(262., 380.);
            // A horizontal row normally offers just a widget's height. Use
            // the remaining clipped viewport for the independent task list.
            let viewport = ui.clip_rect();
            let top = ui.next_widget_position().y.max(viewport.top());
            let height = (viewport.bottom() - top - 46.).max(245.);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(left, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.list(ui, p, items, height),
                );
                ui.vertical(|ui| self.detail(ui, p, items, &mut cmd));
            });
        } else {
            self.list(ui, p, items, 175.);
            self.detail(ui, p, items, &mut cmd);
        }
        ui.add_space(10.);
        ui.weak("仅查看本机记录。提交新检查需要确认工具和工艺配置，LVS 还需要源网表。历史检查不授予放行。");
        cmd
    }

    fn list(&mut self, ui: &mut Ui, p: Option<&Project>, items: &[Project], height: f32) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            for (i, label) in ["全部", "本工程", "待结论", "有报错"].iter().enumerate() {
                if theme::tab(ui, self.filter == i, *label).clicked() {
                    self.filter = i;
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("按任务号或顶层名查找")
                .margin(egui::Margin::symmetric(9, 5))
                .desired_width(f32::INFINITY),
        );
        let query = self.search.trim().to_lowercase();
        let at = records::now();
        let mut clicked = None;
        let mut rows: Vec<_> = self.listing.tasks.iter().collect();
        if let Some(p) = p {
            rows.sort_by_key(|r| (!r.matches(p), p.review.as_ref() != Some(&r.path)));
        }
        ScrollArea::vertical()
            .id_salt("verify_list")
            .min_scrolled_height(height.min(175.))
            .max_height(height)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.;
                let mut any = false;
                for r in rows {
                    let data = &r.data;
                    if (self.filter == 1 && !p.is_some_and(|p| r.matches(p)))
                        || (self.filter == 2
                            && r.final_report()
                            && matches!(r.state(at), "四项通过" | "有报错"))
                        || (self.filter == 3 && r.state(at) != "有报错")
                    {
                        continue;
                    }
                    let name = items
                        .iter()
                        .find(|q| r.matches(q))
                        .map_or_else(|| text(&data["cell"]), |q| q.title.as_str());
                    let kind = if r.progress() {
                        text(&data["kind"])
                    } else {
                        text(&data["mode"])
                    };
                    let label = if name == "—" {
                        kind.to_uppercase()
                    } else {
                        name.into()
                    };
                    let title = format!("{}    ·    {}", label, r.state(at));
                    let desc = format!("{}    {}", title, r.id());
                    if !query.is_empty()
                        && !desc.to_lowercase().contains(&query)
                        && !text(&data["cell"]).to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    any = true;
                    let selected = self.selected.as_ref() == Some(&r.path);
                    let state = r.state(at);
                    let palette = theme::palette(ui);
                    let mut line = egui::text::LayoutJob::default();
                    line.append(
                        &label,
                        0.,
                        egui::TextFormat::simple(
                            egui::TextStyle::Button.resolve(ui.style()),
                            palette.text,
                        ),
                    );
                    line.append(
                        &format!("\n{state}"),
                        0.,
                        egui::TextFormat::simple(
                            egui::TextStyle::Small.resolve(ui.style()),
                            state_color(ui, state),
                        ),
                    );
                    line.append(
                        r.id(),
                        8.,
                        egui::TextFormat::simple(
                            egui::TextStyle::Small.resolve(ui.style()),
                            palette.muted,
                        ),
                    );
                    let row = ui
                        .with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            ui.spacing_mut().button_padding = egui::vec2(12., 6.);
                            ui.visuals_mut().selection.bg_fill = theme::active_fill(ui);
                            ui.selectable_label(selected, line)
                                .on_hover_text(format!("{desc}\n{}", r.path.display()))
                        })
                        .inner;
                    if selected {
                        let mark = row.rect.shrink2(egui::vec2(4., 9.));
                        ui.painter().vline(
                            mark.left(),
                            mark.y_range(),
                            egui::Stroke::new(2.0_f32, theme::active_ink(ui)),
                        );
                    }
                    if row.clicked() {
                        clicked = Some(r.path.clone());
                    }
                }
                if !any && self.scan.is_none() {
                    ui.add_space(6.);
                    let message = if self.filter == 0 && query.is_empty() {
                        "暂无本机任务。可选择工程或导入运行目录。"
                    } else {
                        "没有匹配的任务。请切换筛选项或修改搜索内容。"
                    };
                    ui.colored_label(theme::palette(ui).muted, message);
                }
            });
        if let Some(path) = clicked {
            self.choose(Some(path))
        }
    }

    fn detail(
        &mut self,
        ui: &mut Ui,
        p: Option<&Project>,
        items: &[Project],
        cmd: &mut Option<Command>,
    ) {
        let Some(r) = self
            .listing
            .tasks
            .iter()
            .find(|r| Some(&r.path) == self.selected.as_ref())
        else {
            ui.weak("选择任务可查看进度、报告和同一设计的历史差异。");
            return;
        };
        panel(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.strong(r.id());
                let state = r.state(records::now());
                ui.colored_label(state_color(ui, state), state);
                if let Some(trial) = r.trial {
                    ui.weak(format!("第 {} 轮", trial.saturating_add(1)));
                }
            });
            if r.progress() {
                progress(ui, &r.data);
            } else if r.final_report() {
                ui.label(format!(
                    "{}   ·   {}   ·   {}",
                    text(&r.data["cell"]),
                    text(&r.data["scope"]),
                    text(&r.data["kit"]["kit"])
                ));
                ui.add_space(6.);
                let checked = &r.data["checked"];
                ui.columns(4, |cols| {
                    for (i, (label, result)) in [
                        ("DRC", check(&checked["drc"])),
                        ("LVS", check(&checked["lvs"])),
                        ("ERC", check(&checked["erc"])),
                        (
                            "填充前 STA",
                            r.sta.clone().unwrap_or_else(|| "未记录".into()),
                        ),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let col = &mut cols[i];
                        col.colored_label(crate::theme::palette(col).muted, *label);
                        let state = result.rsplit(" · ").next().unwrap_or(result);
                        col.label(
                            egui::RichText::new(result)
                                .color(state_color(col, state))
                                .strong(),
                        );
                    }
                });
                ui.add_space(7.);
                r.post.show(ui);
                ui.weak("STA 为工程估算。物理检查使用受检版图，历史结果不直接授权签核。");
                if let Some(p) = p.filter(|p| r.candidate(p)) {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !matches!(self.proof, Proof::Pending(_)),
                                crate::theme::primary(ui, "核验版图与报告"),
                            )
                            .on_disabled_hover_text("正在核验摘要，请等待本次读取完成。")
                            .clicked()
                        {
                            let (path, sha, project) = (r.path.clone(), r.sha.clone(), p.clone());
                            let (tx, rx) = mpsc::channel();
                            self.proof = Proof::Pending(rx);
                            std::thread::spawn(move || {
                                let _ = tx.send(records::verify(&path, &sha, &project));
                            });
                            ui.ctx().request_repaint();
                        }
                        match &self.proof {
                            Proof::Idle => {
                                ui.weak("尚未核验本地文件");
                            }
                            Proof::Pending(_) => {
                                ui.spinner();
                                ui.label("核验 SHA-256…");
                            }
                            Proof::Checked(Err(e)) => {
                                ui.colored_label(ui.visuals().error_fg_color, e);
                            }
                            Proof::Checked(Ok(())) => {
                                ui.colored_label(colors(ui).0, "上次核验版图与主报告摘要一致");
                                if ui.button("在版图中复核本次报告").clicked() {
                                    *cmd = Some(Command::ReviewRun(r.path.clone()));
                                }
                            }
                        }
                    });
                } else if let Some((i, q)) = items
                    .iter()
                    .enumerate()
                    .find(|(_, q)| q.gds_sha256.is_some() && r.candidate(q))
                {
                    if ui.button(format!("切换到匹配工程 · {}", q.title)).clicked() {
                        *cmd = Some(Command::Recent(i, false));
                    }
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(colors(ui).1, "未关联当前版图。");
                        if ui.button("选择本轮受检 GDS…").clicked() {
                            self.focus = Some(r.path.clone());
                            *cmd = Some(Command::Pick);
                        }
                    });
                }
                compare(ui, r, &self.listing.tasks, &mut self.baseline);
                reports(ui, r, &mut self.rule);
            } else {
                if r.data["outcome"] == "SUBMITTED" {
                    ui.label(format!(
                        "{}   ·   {}   ·   已提交，等待运行记录",
                        text(&r.data["cell"]),
                        text(&r.data["mode"])
                    ));
                }
                ui.label("没有已完成的检查报告。");
            }
            ui.add_space(5.);
            ui.collapsing("文件与摘要", |ui| {
                ui.label(r.path.display().to_string());
                ui.monospace(format!("JSON   {}", r.sha));
                if let Some(pin) = r.layout() {
                    ui.monospace(format!("GDS    {pin}"));
                }
                if let Some(sha) = r.data["kit"]["source_sha256"].as_str() {
                    ui.monospace(format!("CDL    {sha}"));
                }
            });
        });
    }
}
