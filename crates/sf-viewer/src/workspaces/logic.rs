//! Snapshot the editor or the selected DB revision, never the current directory.
//! Keep logic evidence separate from DRC/LVS and from the release decision.
use super::*;
use sf_core::sha256::digest;
use std::{
    env, fs,
    process::{Command, Stdio},
    time::SystemTime,
};
mod wave;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Rtl,
    Syn,
    Gate,
    Route,
}
use Check::*;
impl Check {
    fn label(self) -> &'static str {
        match self {
            Rtl => "RTL 仿真",
            Syn => "综合后等价检查",
            Gate => "门级仿真",
            Route => "布线后等价检查",
        }
    }
    fn op(self) -> &'static str {
        match self {
            Rtl => "simulate-rtl",
            Syn => "equiv-synth",
            Gate => "simulate-gate",
            Route => "equiv-route",
        }
    }
    fn rev(self) -> usize {
        match self {
            Rtl => 0,
            Syn | Gate => 1,
            Route => 3,
        }
    }
    fn available(self, revision: usize, dirty: bool) -> bool {
        self == Rtl || (!dirty && revision >= self.rev())
    }
}

#[derive(Clone, PartialEq)]
struct Settings {
    cycles: u32,
    top: String,
    vectors: Option<PathBuf>,
    map: Option<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            cycles: 32,
            top: String::new(),
            vectors: None,
            map: None,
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
    history: [Option<Result<Record, String>>; 4],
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
    if matches!(check, Rtl | Gate) {
        if check == Rtl && !settings.top.trim().is_empty() {
            cmd.arg("--top").arg(settings.top.trim());
        }
        if let Some(file) = &settings.vectors {
            cmd.arg("--vectors").arg(file);
        } else {
            cmd.arg("--cycles").arg(settings.cycles.to_string());
        }
    } else if let Some(file) = &settings.map {
        cmd.arg("--map").arg(file);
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
        !head.is_empty() && report["binding"]["stage_head"] == head
    };
    if !matches
        || report["release_allowed"] != false
        || report["stage"]
            != match check {
                Rtl => "rtl",
                Syn => "syn",
                Gate => "gate",
                Route => "route",
            }
    {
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
    let name = p
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .unwrap_or("自动");
    if ui.button(format!("{title} · {name}…")).clicked()
        && let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
    {
        *p = Some(path);
    }
    if p.is_some() && ui.small_button("×").on_hover_text("恢复自动选择").clicked() {
        *p = None;
    }
}
impl Checks {
    fn panel(&mut self, ui: &mut Ui, items: &[Check], rev: usize, rtl: &str, dirty: bool) {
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
            Rtl => "使用当前草稿  ·  两态功能仿真  ·  没有期望值时只记录波形",
            _ if dirty => "工程草稿已修改，请另存并重新运行流程，或放弃修改后检查原设计库",
            k if rev < k.rev() => "请运行流程或打开已完成当前阶段的设计库",
            Syn => "r1  ·  RTL 与综合网表  ·  形式证明与同激励门级对比分开记录，无 SDF 延时",
            _ => "r3  ·  RTL 与布线数据库重建网表  ·  实际版图连通性仍需提取和 LVS",
        };
        ui.colored_label(crate::theme::color(ui, MUTED), RichText::new(note).small());
        for k in [Rtl, Syn, Gate, Route] {
            if (items[0] == Rtl) == (k == Rtl)
                && !self.queue.contains(&k)
                && let Some(result) = &self.history[k as usize]
            {
                match result {
                    Ok(record) => record.display(ui, k, rtl, dirty, &self.settings),
                    Err(e) => {
                        ui.colored_label(
                            crate::theme::color(ui, WARN),
                            format!("{} 未完成 · {e}", k.label()),
                        );
                    }
                }
            }
        }
    }
    fn actions(&mut self, ui: &mut Ui, items: &[Check], rev: usize, dirty: bool) {
        for k in items {
            let text = RichText::new(k.label())
                .strong()
                .color(crate::theme::color(ui, ACCENT));
            if ui
                .add_enabled(k.available(rev, dirty), egui::Button::new(text))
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
        choose(ui, "激励", &mut self.settings.vectors);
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
            Module::Rtl => &[Rtl],
            Module::Synthesis => &[Syn, Gate],
            Module::Routing => &[Route],
            _ => &[],
        };
        if !items.is_empty() {
            egui::Frame::new()
                .corner_radius(6)
                .inner_margin(10)
                .stroke(egui::Stroke::new(1.0_f32, crate::theme::color(ui, STROKE)))
                .show(ui, |ui| self.panel(ui, items, rev, rtl, dirty));
        }
        if self.active.is_none()
            && let Some(k) = self.queue.pop_front()
        {
            if !k.available(rev, dirty) {
                self.queue.clear();
                return;
            }
            let source = (k == Rtl).then(|| rtl.to_owned());
            let head = data.results.heads[k.rev()].clone();
            let db = db.map(Path::to_owned);
            let settings = self.settings.clone();
            self.history[k as usize] = None;
            self.active = Some(k);
            self.pending = Some(job(ui.ctx(), move || {
                execute(k, source, db, head, settings)
            }));
            ui.ctx().request_repaint();
        }
    }
}
impl Record {
    fn display(&self, ui: &mut Ui, k: Check, rtl: &str, dirty: bool, settings: &Settings) {
        let stale = match k {
            Rtl => self.source.as_deref() != Some(rtl) || self.settings.top != settings.top,
            _ => dirty,
        } || match k {
            Rtl | Gate => {
                self.settings.cycles != settings.cycles || self.settings.vectors != settings.vectors
            }
            _ => self.settings.map != settings.map,
        };
        let r = &self.report;
        let status = r["status"].as_str().unwrap_or("INCOMPLETE");
        let text = match status {
            "SIMULATED" => "已仿真",
            "PASS" => "一致",
            "FAIL" => "发现差异",
            "EQUIVALENT" => "等价",
            "DIFFERENT" => "不等价",
            _ => "未能判定",
        };
        let tint = if stale {
            MUTED
        } else if matches!(status, "PASS" | "EQUIVALENT") {
            ACCENT
        } else if status == "SIMULATED" {
            BLUE
        } else {
            WARN
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(k.label());
            if stale {
                ui.colored_label(crate::theme::color(ui, WARN), "历史结果 · 输入已更改");
            }
            ui.colored_label(
                crate::theme::color(ui, tint),
                RichText::new(format!("{text}  {status}")).strong(),
            );
            ui.monospace(r["top"].as_str().unwrap_or(""));
            if matches!(k, Rtl | Gate) {
                if status == "SIMULATED" {
                    ui.label(format!("{} 周期 · 未指定期望值", r["cycles"]));
                } else {
                    ui.label(format!(
                        "{} 周期 · {} 次比较 · {} 处不一致",
                        r["cycles"], r["comparisons"], r["mismatches"]
                    ));
                }
                if ui.small_button("复制 VCD 路径").clicked() {
                    ui.ctx()
                        .copy_text(self.folder.join("wave.vcd").display().to_string());
                }
            } else {
                ui.label(format!("证明 {}/{}", r["proved"], r["comparisons"]));
            }
            if ui
                .small_button("复制报告路径")
                .on_hover_text(self.folder.display().to_string())
                .clicked()
            {
                ui.ctx()
                    .copy_text(self.folder.join("manifest.json").display().to_string());
            }
        });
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
        for k in [Syn, Gate, Route] {
            assert!(!k.available(5, true));
        }
    }
}
