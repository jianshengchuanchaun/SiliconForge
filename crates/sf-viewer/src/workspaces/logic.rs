//! Snapshot the editor or the selected DB revision, never the current directory.
//! Keep logic evidence separate from DRC/LVS and from the release decision.
use super::*;
use sf_core::sha256::digest;
use std::{
    env, fs,
    process::{Command, Stdio},
    time::SystemTime,
};
mod dashboard;
mod wave;
pub(super) use dashboard::receipt;
pub(super) use dashboard::{Location, range};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Rtl,
    Syn,
    Gate,
    Route,
    Bench,
    FourRtl,
    FourGate,
    Sdf,
    Suite,
    Repair,
}
use Check::*;
impl Check {
    fn draft(self) -> bool {
        matches!(self, Rtl | FourRtl | Bench)
    }
    fn stage(self) -> &'static str {
        match self {
            Rtl | FourRtl => "rtl",
            Syn => "syn",
            Gate | FourGate => "gate",
            Route => "route",
            Bench => "bench",
            Sdf => "sdf",
            Suite => "suite",
            Repair => "repair",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Bench => "生成 Testbench",
            FourRtl => "四态 RTL 仿真",
            FourGate => "四态门级",
            Sdf => "SDF 反标仿真",
            Suite => "Agent 串联验证",
            Repair => "副本诊断与修复",
            Rtl => "两态 RTL",
            Syn => "综合后等价检查",
            Gate => "门级仿真",
            Route => "布线后等价检查",
        }
    }
    fn op(self) -> &'static str {
        match self {
            Bench => "testbench",
            FourRtl => "four-rtl",
            FourGate => "four-gate",
            Sdf => "simulate-sdf",
            Suite => "verify-suite",
            Repair => "repair-logic",
            Rtl => "simulate-rtl",
            Syn => "equiv-synth",
            Gate => "simulate-gate",
            Route => "equiv-route",
        }
    }
    fn rev(self) -> usize {
        match self {
            Rtl | FourRtl | Bench => 0,
            Syn | Gate | FourGate => 1,
            Route | Sdf | Suite | Repair => 3,
        }
    }
    fn available(self, revision: usize, dirty: bool) -> bool {
        self.draft()
            || (!dirty
                && revision
                    >= if matches!(self, Suite | Sdf) {
                        5
                    } else {
                        self.rev()
                    })
    }
}

#[derive(Clone, PartialEq)]
struct Settings {
    cycles: u32,
    top: String,
    vectors: Option<PathBuf>,
    map: Option<PathBuf>,
    sdf: Option<PathBuf>,
    corner: String,
    fault: usize,
    reference: Option<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            cycles: 32,
            top: String::new(),
            vectors: None,
            map: None,
            sdf: None,
            corner: String::new(),
            fault: 0,
            reference: None,
        }
    }
}
struct Record {
    folder: PathBuf,
    report: Value,
    source: Option<String>,
    settings: Settings,
}
#[derive(Default)]
pub(super) struct Checks {
    settings: Settings,
    pending: Option<Reply<Record>>,
    active: Option<Check>,
    queue: std::collections::VecDeque<Check>,
    history: [Option<Result<Record, String>>; 10],
    location: Option<Location>,
}

fn scratch() -> Result<PathBuf, String> {
    let root = if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
    }
    .filter(|p| p.is_absolute())
    .ok_or("找不到本地数据目录")?
    .join("SiliconForge/Studio/logic");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let dir = root.join(format!("{stamp}-{}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn execute(
    check: Check,
    source: Option<String>,
    db: Option<PathBuf>,
    head: String,
    timing_head: String,
    settings: Settings,
) -> Result<Record, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let cli = exe.with_file_name(if cfg!(windows) {
        "siliconforge.exe"
    } else {
        "siliconforge"
    });
    if !cli.is_file() || cli.is_symlink() {
        return Err("请将 siliconforge 命令行程序与 Studio 安装在同一个目录".into());
    }
    let root = scratch()?;
    let folder = root.join("result");
    let mut cmd = Command::new(cli);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::null()).args(["db", check.op()]);
    if let Some(rtl) = &source {
        let file = root.join("draft.v");
        fs::write(&file, rtl).map_err(|e| e.to_string())?;
        cmd.arg(file);
    } else {
        cmd.arg(db.ok_or("尚未选择设计库")?);
    }
    cmd.arg(&folder);
    if check == Repair {
        if settings.fault == 0 {
            cmd.arg("--reference")
                .arg(settings.reference.as_ref().ok_or("请选择可信参考设计库")?);
        } else {
            cmd.arg("--fault")
                .arg(["", "wrong-gate", "swap-outputs", "missing-via"][settings.fault]);
        }
    }
    if matches!(check, Sdf | Suite) {
        if let Some(file) = &settings.sdf {
            cmd.arg("--sdf").arg(file);
        }
        if !settings.corner.trim().is_empty() {
            cmd.arg("--corner").arg(settings.corner.trim());
        }
    }
    if matches!(check, Syn | Route | Suite)
        && let Some(file) = &settings.map
    {
        cmd.arg("--map").arg(file);
    }
    if !matches!(check, Syn | Route | Repair) {
        if check.draft() && !settings.top.trim().is_empty() {
            cmd.arg("--top").arg(settings.top.trim());
        }
        if let Some(file) = &settings.vectors {
            cmd.arg("--vectors").arg(file);
        } else {
            cmd.arg("--cycles").arg(settings.cycles.to_string());
        }
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let error = serde_json::from_slice::<Value>(&out.stderr).unwrap_or_default();
        return Err(format!(
            "{}  ·  {}",
            error["message"]
                .as_str()
                .unwrap_or("任务未完成，请检查 Python、Yosys 及求解器安装"),
            root.display()
        ));
    }
    let report: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let matches = if let Some(text) = &source {
        report["binding"]["rtl_sha256"] == digest(text.as_bytes())
    } else {
        !head.is_empty()
            && report["binding"]["stage_head"] == head
            && (!matches!(check, Sdf | Suite)
                || (!timing_head.is_empty() && report["binding"]["timing_head"] == timing_head))
    };
    if !matches || report["release_allowed"] != false || report["stage"] != check.stage() {
        return Err("结果与当前输入或阶段不匹配，请刷新工程".into());
    }
    Ok(Record {
        folder,
        report,
        settings,
        source,
    })
}
fn choose(ui: &mut Ui, title: &str, p: &mut Option<PathBuf>) {
    let (kind, ext) = if title == "SDF" {
        ("SDF", "sdf")
    } else {
        ("JSON", "json")
    };
    let name = p
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .unwrap_or("自动");
    let label = if name.chars().count() > 18 {
        format!("{title} · {}…", name.chars().take(16).collect::<String>())
    } else {
        format!("{title} · {name}…")
    };
    if ui
        .button(label)
        .on_hover_text(
            p.as_ref()
                .map(|file| file.display().to_string())
                .unwrap_or_else(|| format!("选择{title}文件")),
        )
        .clicked()
        && let Some(path) = rfd::FileDialog::new().add_filter(kind, &[ext]).pick_file()
    {
        *p = Some(path);
    }
    if p.is_some() && ui.small_button("×").on_hover_text("恢复自动选择").clicked() {
        *p = None;
    }
}
impl Checks {
    pub(super) fn take_location(&mut self) -> Option<Location> {
        self.location.take()
    }
    fn panel(
        &mut self,
        ui: &mut Ui,
        items: &[Check],
        rev: usize,
        rtl: &str,
        dirty: bool,
        data: &Loaded,
    ) {
        ui.set_min_width(ui.available_width().max(0.));
        let editable = self.active.is_none() && self.queue.is_empty();
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal_wrapped(|ui| self.actions(ui, items, rev, dirty));
        });
        if let Some(k) = self.active {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "{}  ·  运行中，后续 {} 项",
                    k.label(),
                    self.queue.len()
                ));
                if !self.queue.is_empty() && ui.small_button("取消后续").clicked() {
                    self.queue.clear();
                }
            });
        }
        let note = match items[0] {
            Rtl => "当前草稿 · 四态寄存器初值 X · 无期望仅记录波形，生成测试台不代表验证通过",
            Suite if dirty => "工程草稿有修改，历史记录对应原设计。另存副本并完成实现后可验证。",
            Suite if rev < 5 => {
                "联合验证需要 r5 时序数据库。请先完成综合、布局、布线、GDS 和时序分析。"
            }
            Suite => {
                "只读当前数据库 · 逻辑验证采用同一激励。物理检查、独立提取和人工审批另行确认。"
            }
            _ if dirty => "工程草稿已修改，请另存并重新运行流程，或放弃修改后检查原设计库",
            k if rev < k.rev() => "请运行流程或打开已完成当前阶段的设计库",
            Syn => "r1  ·  RTL 与综合网表  ·  形式证明与同激励门级对比分开记录，无 SDF 延时",
            _ => "r3  ·  RTL 与布线数据库重建网表  ·  实际版图连通性仍需提取和 LVS",
        };
        let colors = crate::theme::palette(ui);
        let tone = if items[0] == Suite && (dirty || rev < 5) {
            colors.warn
        } else {
            colors.muted
        };
        ui.colored_label(tone, RichText::new(note).small());
        if items[0] == Suite {
            dashboard::overview(ui, data, &mut self.location, dirty);
        }
        for k in [
            Bench, FourRtl, Rtl, Suite, Repair, Syn, FourGate, Gate, Route, Sdf,
        ] {
            if (items[0] == Suite || items[0].draft() == k.draft())
                && !self.queue.contains(&k)
                && let Some(result) = &self.history[k as usize]
            {
                match result {
                    Ok(record) => {
                        ui.push_id(("logic-record", k as usize), |ui| {
                            record.display(ui, k, rtl, dirty, &self.settings);
                            if !dirty {
                                dashboard::evidence(
                                    ui,
                                    &record.report,
                                    &record.folder,
                                    data,
                                    &mut self.location,
                                );
                            }
                        })
                        .inner
                    }
                    Err(e) => {
                        ui.colored_label(colors.bad, format!("{} 未完成 · {e}", k.label()));
                    }
                }
            }
        }
    }
    fn actions(&mut self, ui: &mut Ui, items: &[Check], rev: usize, dirty: bool) {
        for k in items {
            let button = if *k == Suite {
                crate::theme::primary(ui, k.label())
            } else {
                egui::Button::new(k.label())
            };
            let hint = if dirty && !k.draft() {
                "请先保存草稿并重新实现，或放弃草稿修改。".into()
            } else if !k.available(rev, dirty) {
                let required = if matches!(k, Suite | Sdf) { 5 } else { k.rev() };
                format!("此检查需要 r{required} 或更高版本的设计库。")
            } else {
                "请等待当前任务完成。".into()
            };
            if ui
                .add_enabled(k.available(rev, dirty), button)
                .on_disabled_hover_text(hint)
                .clicked()
            {
                self.queue.push_back(*k);
            }
        }
        if items[0] == Rtl {
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.top)
                    .hint_text("自动顶层")
                    .desired_width(108.),
            );
        }
        if self.settings.vectors.is_none() {
            ui.add(
                egui::DragValue::new(&mut self.settings.cycles)
                    .range(1..=4096)
                    .suffix(" 周期"),
            );
        }
        if items[0] == Suite {
            let s = &mut self.settings;
            let custom = s.vectors.is_some()
                || s.sdf.is_some()
                || s.map.is_some()
                || !s.corner.trim().is_empty();
            ui.menu_button(
                if custom {
                    "验证设置 · 自定义"
                } else {
                    "验证设置"
                },
                |ui| {
                    ui.set_min_width(265.);
                    ui.set_max_width(345.);
                    ui.weak("联合验证与 SDF 反标使用以下输入");
                    ui.horizontal_wrapped(|ui| choose(ui, "激励", &mut s.vectors));
                    ui.horizontal_wrapped(|ui| choose(ui, "SDF", &mut s.sdf));
                    ui.horizontal_wrapped(|ui| choose(ui, "状态映射", &mut s.map));
                    ui.horizontal_wrapped(|ui| {
                        ui.label("工况");
                        ui.add(
                            egui::TextEdit::singleline(&mut s.corner)
                                .hint_text("默认首角")
                                .desired_width(172.),
                        );
                    });
                },
            )
            .response
            .on_hover_text("选择激励、SDF、状态映射和时序工况");
            ui.separator();
            dashboard::repair_controls(ui, &mut self.settings, &mut self.queue, rev, dirty);
            return;
        }
        choose(ui, "激励", &mut self.settings.vectors);
        if items[0] == Route {
            choose(ui, "SDF", &mut self.settings.sdf);
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.corner)
                    .hint_text("工况 · 默认首角")
                    .desired_width(135.),
            );
        }
        if items[0] != Rtl {
            choose(ui, "状态映射", &mut self.settings.map);
            let label = if rev >= 3 {
                "串联检查 r1 → r3"
            } else {
                "串联检查 r1"
            };
            if ui
                .add_enabled(Syn.available(rev, dirty), egui::Button::new(label))
                .on_hover_text("依次执行综合后证明、门级对比，并在具备 r3 时执行布线后证明")
                .clicked()
            {
                self.queue.extend(
                    [Syn, Gate, Route]
                        .into_iter()
                        .filter(|k| k.available(rev, dirty)),
                );
            }
        }
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        module: Module,
        data: &Loaded,
        db: Option<&Path>,
        rtl: &str,
        dirty: bool,
    ) {
        let rev = if data.db_error.is_none() && db.is_some() {
            data.results.revision
        } else {
            0
        };
        if let Some(done) = poll(&mut self.pending, ui.ctx())
            && let Some(k) = self.active.take()
        {
            self.history[k as usize] = Some(done);
        }
        let items: &[Check] = match module {
            Module::Rtl => &[Rtl, FourRtl, Bench],
            Module::Synthesis => &[Syn, Gate, FourGate],
            Module::Routing => &[Route, Sdf],
            Module::Verification => &[Suite, Sdf],
            _ => &[],
        };
        if !items.is_empty() {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8., 4.);
                self.panel(ui, items, rev, rtl, dirty, data);
            });
        }
        if self.active.is_none()
            && let Some(k) = self.queue.pop_front()
        {
            if !k.available(rev, dirty) {
                self.queue.clear();
                return;
            }
            let source = k.draft().then(|| rtl.to_owned());
            let head = data.results.heads[k.rev()].clone();
            let timing_head = data.results.heads[5].clone();
            let db = db.map(Path::to_owned);
            let settings = self.settings.clone();
            self.history[k as usize] = None;
            self.active = Some(k);
            self.pending = Some(job(ui.ctx(), move || {
                execute(k, source, db, head, timing_head, settings)
            }));
            ui.ctx().request_repaint();
        }
    }
}
impl Record {
    fn settings_changed(&self, k: Check, settings: &Settings) -> bool {
        (k.draft() && self.settings.top != settings.top)
            || (!matches!(k, Syn | Route | Repair)
                && (self.settings.vectors != settings.vectors
                    || (settings.vectors.is_none() && self.settings.cycles != settings.cycles)))
            || (matches!(k, Suite | Sdf)
                && (self.settings.sdf != settings.sdf || self.settings.corner != settings.corner))
            || (matches!(k, Syn | Route | Suite) && self.settings.map != settings.map)
            || (k == Repair
                && (self.settings.fault != settings.fault
                    || (settings.fault == 0 && self.settings.reference != settings.reference)))
    }

    fn display(&self, ui: &mut Ui, k: Check, rtl: &str, dirty: bool, settings: &Settings) {
        let stale = self.settings_changed(k, settings)
            || if k.draft() {
                self.source.as_deref() != Some(rtl)
            } else {
                dirty
            };
        let r = &self.report;
        let status = r["status"].as_str().unwrap_or("INCOMPLETE");
        let text = match status {
            "REVERIFIED" => "副本复验完成",
            "REPAIRED" => "证明已恢复",
            "TIMING_FAILED" => "时序失败",
            "GENERATED" => "已生成",
            "CHECKS_PASSED" => "检查通过",
            "REVIEW_REQUIRED" => "待复核",
            "SIMULATED" => "已仿真",
            "PASS" => "一致",
            "FAIL" => "发现差异",
            "EQUIVALENT" => "等价",
            "DIFFERENT" => "不等价",
            _ => "未能判定",
        };
        let p = crate::theme::palette(ui);
        let tint = if stale {
            p.muted
        } else {
            dashboard::status_color(ui, status)
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(k.label());
            if stale {
                ui.colored_label(crate::theme::color(ui, WARN), "历史结果 · 输入已更改");
            }
            ui.colored_label(tint, RichText::new(format!("{text}  {status}")).strong());
            ui.monospace(r["top"].as_str().unwrap_or(""));
            if matches!(k, Rtl | Gate | FourRtl | FourGate | Sdf) {
                if status == "SIMULATED" {
                    ui.label(format!("{} 周期 · 未指定期望值", r["cycles"]));
                } else {
                    ui.label(format!(
                        "{} 周期 · {} 次比较 · {} 处不一致",
                        r["cycles"], r["comparisons"], r["mismatches"]
                    ));
                }
                dashboard::copy_path(ui, "复制 VCD 路径", &self.folder.join("wave.vcd"));
            } else if k == Bench {
                ui.label(format!(
                    "{} 周期 · {} 个期望值",
                    r["cycles"], r["expected_samples"]
                ));
                dashboard::copy_path(ui, "复制 Testbench 路径", &self.folder.join("tb.v"));
                dashboard::copy_path(ui, "复制激励路径", &self.folder.join("vectors.json"));
            } else if k != Suite {
                ui.label(format!("证明 {}/{}", r["proved"], r["comparisons"]));
            }
            dashboard::copy_path(ui, "复制报告路径", &self.folder.join("manifest.json"));
        });
        if matches!(k, FourGate | FourRtl) {
            ui.label(format!("含 X/Z 的输出采样  {}", r["unknown_samples"]));
        }
        if k == Sdf {
            ui.label(format!(
                "{}   ·   IOPATH {}   ·   INTERCONNECT {}   ·   SETUPHOLD {}   ·   时序违规 {}",
                r["corner"].as_str().unwrap_or_default(),
                r["iopaths"],
                r["interconnects"],
                r["setupholds"],
                r["timing_violations"]
            ));
            if !r["first_violation"].is_null() {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    r["first_violation"].to_string(),
                );
            }
        }
        if let Some(reason) = r["reason"].as_str() {
            ui.colored_label(crate::theme::color(ui, WARN), reason);
        }
        if let Some(counterexample) = r.get("counterexample").filter(|v| !v.is_null()) {
            egui::CollapsingHeader::new("查看反例")
                .id_salt(("witness", k as usize))
                .show(ui, |ui| {
                    ui.monospace(counterexample.to_string());
                });
        }
        if !r["first_mismatch"].is_null() {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                format!("首次不一致   {}", r["first_mismatch"]),
            );
        }
        if let Some(signals) = r["preview"].as_array()
            && !signals.is_empty()
        {
            egui::CollapsingHeader::new("波形预览  ·  点击选取周期，完整数据见 VCD")
                .id_salt(("wave", k as usize))
                .default_open(true)
                .show(ui, |ui| wave::show(ui, signals));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_and_stage_gates() {
        assert!(Rtl.available(0, true));
        assert!(Syn.available(1, false));
        assert!(!Gate.available(0, false));
        assert!(!Route.available(2, false));
        assert!(Route.available(3, false));
        for k in [Sdf, Suite] {
            assert!(!k.available(4, false));
            assert!(k.available(5, false));
            assert_eq!(k.rev(), 3);
        }
        for k in [Syn, Gate, Route, FourGate, Sdf, Suite, Repair] {
            assert!(!k.available(5, true));
        }
    }
}
