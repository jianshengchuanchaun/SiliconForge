//! Interactive local plan preview, one-shot approval and background dispatch.
use super::{Action, egui, path_label, runner, theme};
use egui::Ui;
use serde_json::Value;
use sf_agent::{control::Task, intent};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::Duration,
};
mod chat;
mod connections;
mod history;

const PHASES: [(&str, &str); 5] = [
    ("synth", "综合"),
    ("place", "布局"),
    ("route", "布线"),
    ("stream", "GDS"),
    ("sta", "STA"),
];
const DEFAULT: &str = "从 RTL 跑到 GDS，执行 STA 和联合验证，512 周期";
const DRILL: &str = "演练缺失过孔并修复复验，512 周期";

struct Preview {
    task: Task,
    pin: String,
    plan: intent::Plan,
    generation: u64,
}
enum Message {
    Event(Value),
    End(Result<Value, String>),
}
#[derive(Default)]
struct Run {
    root: PathBuf,
    project: Option<PathBuf>,
    source_db: Option<PathBuf>,
    primary: PathBuf,
    repaired: Option<PathBuf>,
    control: Arc<AtomicU8>,
    rx: Option<mpsc::Receiver<Message>>,
    events: Vec<Value>,
    result: Option<Result<Value, String>>,
}
#[derive(Default)]
pub(super) struct Hub {
    tab: usize,
    tab_epoch: u64,
    project_pin: Option<String>,
    snapshot_head: Option<String>,
    links: connections::Connections,
    text: String,
    form_epoch: u64,
    preview: Option<Preview>,
    error: Option<String>,
    fault: Option<PathBuf>,
    trusted: Option<PathBuf>,
    run: Run,
}

impl Run {
    fn belongs_to(&self, project: Option<&Path>, db: Option<&Path>) -> bool {
        super::task_matches(
            project,
            db,
            self.project.as_deref(),
            self.source_db.as_deref(),
            &self.primary,
            self.repaired.as_deref(),
        )
    }

    fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        loop {
            let result = match rx.try_recv() {
                Ok(Message::Event(event)) => {
                    self.events.push(event);
                    continue;
                }
                Ok(Message::End(r)) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("任务意外中断，请检查本轮文件".into()),
            };
            self.rx = None;
            self.result = Some(result);
            return;
        }
    }
    fn start(preview: Preview, db: Option<&Path>) -> Result<Self, String> {
        let Preview {
            task, pin, plan, ..
        } = preview;
        let root = task.out.clone();
        std::fs::create_dir_all(root.parent().ok_or("缺少输出目录")?)
            .map_err(|_| "无法创建任务输出目录")?;
        let mut repaired = plan
            .repair
            .map(|r| root.join(format!("diagnostic-{r}/diagnosis/repaired")));
        let (primary, project, source_db) = if task.reference.is_some() {
            (
                repaired.take().ok_or("未指定修复类型")?,
                None,
                Some(task.input.clone()),
            )
        } else {
            (
                root.join("db"),
                Some(task.input.clone()),
                db.map(Path::to_owned),
            )
        };
        let (tx, rx) = mpsc::channel();
        let control = Arc::new(AtomicU8::new(0));
        let signal = control.clone();
        std::thread::Builder::new()
            .name("agent-session".into())
            .spawn(move || {
                let result = task.run(&pin, |event| {
                    if tx.send(Message::Event(event.clone())).is_err() {
                        return false;
                    }
                    loop {
                        match signal.load(Ordering::Acquire) {
                            0 => return true,
                            1 => std::thread::sleep(Duration::from_millis(80)),
                            _ => return false,
                        }
                    }
                });
                let _ = tx.send(Message::End(result));
            })
            .map_err(|_| "无法启动本地任务")?;
        Ok(Self {
            root,
            primary,
            project,
            source_db,
            repaired,
            control,
            rx: Some(rx),
            ..Default::default()
        })
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Hub {
    fn uncheck_ballot(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.task.allow_remote_ballot = false;
        }
    }
    fn select_tab(&mut self, tab: usize) {
        if self.tab != tab {
            // A click authorizes the visible preview only, never a later visit.
            self.uncheck_ballot();
            self.tab = tab;
            self.tab_epoch = self.tab_epoch.wrapping_add(1);
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.run.rx.is_some() || self.links.busy()
    }
    pub(super) fn engaged(&self) -> bool {
        !self.text.trim().is_empty()
            || self.preview.is_some()
            || self.error.is_some()
            || self.links.codex().is_some()
            || self.links.api().is_some()
            || self.links.qwen().is_some()
            || self.busy()
    }
    pub(super) fn pause(&self) {
        if self.run.rx.is_some() {
            let _ = self
                .run
                .control
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    pub(super) fn stop(&self) {
        self.run.control.store(2, Ordering::Release);
    }
    pub(super) fn poll(&mut self) {
        self.links.poll();
        self.run.poll();
    }
    pub(super) fn running_input(&self) -> Option<&Path> {
        self.run.rx.as_ref().and(self.run.project.as_deref())
    }
    pub(super) fn project(&self, db: &Path) -> Option<PathBuf> {
        (self.run.primary == db || self.run.repaired.as_deref() == Some(db))
            .then(|| self.run.project.clone())
            .flatten()
    }
    pub(super) fn tabs(
        &mut self,
        ui: &mut Ui,
        db: Option<&Path>,
        busy: bool,
    ) -> Option<Option<Action>> {
        let palette = theme::palette(ui);
        ui.horizontal_wrapped(|ui| {
            for (i, name) in ["任务编排", "连接管理", "运行记录"].iter().enumerate() {
                if theme::tab(ui, self.tab == i, *name).clicked() {
                    self.select_tab(i);
                }
            }
            ui.separator();
            let controller = if self.links.codex().is_some() {
                "Codex 主控"
            } else {
                "原生主控"
            };
            ui.colored_label(palette.text, controller);
            for (linked, name) in [
                (self.links.qwen().is_some(), "Qwen"),
                (self.links.api().is_some(), "API"),
            ] {
                if linked {
                    ui.colored_label(palette.accent, format!("+ {name} 复核"));
                }
            }
            if busy {
                ui.spinner();
                ui.colored_label(
                    palette.muted,
                    if self.links.busy() {
                        "连接处理中"
                    } else if self.run.rx.is_some() && self.run.control.load(Ordering::Acquire) != 0
                    {
                        "等待阶段结束"
                    } else {
                        "任务进行中"
                    },
                );
            }
        });
        ui.add_space(8.);
        match self.tab {
            1 => {
                self.links.show(ui, busy);
                Some(None)
            }
            2 => Some(self.history(ui, db, busy)),
            _ => None,
        }
    }
    fn prepare(
        &self,
        project: Option<&Path>,
        parent: &Path,
        chat: Option<&str>,
    ) -> Result<Preview, String> {
        let text = chat.unwrap_or(&self.text);
        let plan = intent::parse(text)?;
        let reference = plan.repair.as_deref() == Some("reference");
        let (input, reference) = if reference {
            // A conversation is bound to the active RTL project. Never reuse
            // database selections left in the repair form for another design.
            if chat.is_some() {
                return Err("请在任务编排中选择待修库和可信参考库，再生成对照修复计划。".into());
            }
            if self.links.codex().is_some() {
                return Err("对照修复请先断开 Codex，使用原生主控。".into());
            }
            (
                self.fault.clone().ok_or("请选择待修数据库")?,
                Some(self.trusted.clone().ok_or("请选择可信参考库")?),
            )
        } else {
            (project.ok_or("请选择 RTL 工程")?.to_owned(), None)
        };
        if text.to_ascii_lowercase().contains("codex") && self.links.codex().is_none() {
            return Err("请先在连接管理中连接 Codex".into());
        }
        let task = Task {
            cli: crate::pdk::cli()?.get_program().into(),
            input,
            out: runner::unique(parent),
            text: text.to_owned(),
            codex: self.links.codex(),
            qwen: self.links.qwen(),
            local_decisions: self.links.local_decisions(),
            api: self.links.api(),
            allow_remote_ballot: false,
            reference,
        };
        let pin = task.pin()?;
        if task.reference.is_none()
            && self
                .project_pin
                .as_ref()
                .is_some_and(|expected| expected != &pin)
        {
            return Err("工程文件与最近工程快照不一致，请重新打开输入工程后再生成计划。".into());
        }
        Ok(Preview {
            task,
            pin,
            plan,
            generation: self.links.generation(),
        })
    }
    pub(super) fn layout_links(&mut self, ui: &mut Ui, blocked: bool) -> Option<Action> {
        if let Some(action) = self.tabs(ui, None, blocked) {
            return action;
        }
        ui.weak("打开 RTL 工程后可在这里输入中英文任务。");
        None
    }
    pub(super) fn plan(
        &mut self,
        ui: &mut Ui,
        project: Option<&Path>,
        db: Option<&Path>,
        parent: &Path,
        busy: bool,
    ) -> bool {
        let mut start = false;
        ui.add_enabled_ui(!busy, |ui| {
            let palette = theme::palette(ui);
            theme::section(ui, "设计任务");
            ui.vertical(|ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    super::field_name(ui, "任务模板");
                    for (name, task) in [
                        ("全流程验证", DEFAULT),
                        ("仅布局", "只跑到布局"),
                        ("副本演练", DRILL),
                        ("对照修复", "对照可信库修复并复验"),
                    ] {
                        if ui
                            .selectable_label(self.text == task, name)
                            .on_hover_text(task)
                            .clicked()
                        {
                            self.text = task.into();
                            self.error = None;
                        }
                    }
                });
                ui.add_space(4.);
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut self.text)
                            .id_salt(("agent.task.text", self.form_epoch))
                            .desired_rows(3)
                            .margin(egui::Margin::symmetric(12, 8))
                            .desired_width(f32::INFINITY)
                            .hint_text(DEFAULT),
                    )
                    .changed()
                {
                    self.error = None;
                }
                if intent::parse(&self.text).is_ok_and(|p| p.repair.as_deref() == Some("reference"))
                {
                    for (label, path) in [
                        ("选择待修库", &mut self.fault),
                        ("选择可信库", &mut self.trusted),
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(label).clicked()
                                && let Some(p) = rfd::FileDialog::new().pick_folder()
                            {
                                *path = Some(p);
                                self.preview = None;
                            }
                            if let Some(p) = path {
                                path_label(ui, p);
                            }
                        });
                    }
                }
                if self.preview.as_ref().is_some_and(|p| {
                    p.task.text != self.text
                        || p.task.out.parent() != Some(parent)
                        || p.generation != self.links.generation()
                        || (p.task.reference.is_none() && Some(p.task.input.as_path()) != project)
                }) {
                    self.preview = None;
                }
                ui.add_space(4.);
                ui.horizontal_wrapped(|ui| {
                    let button = if self.preview.is_none() {
                        theme::primary(ui, "生成计划")
                    } else {
                        egui::Button::new("生成计划")
                    };
                    if ui
                        .add(button)
                        .on_hover_text("预览各阶段和复核范围，确认后才开始执行。")
                        .clicked()
                    {
                        if self.text.trim().is_empty() {
                            self.text = DEFAULT.into();
                        }
                        match self.prepare(project, parent, None) {
                            Ok(p) => {
                                self.preview = Some(p);
                                self.error = None;
                            }
                            Err(e) => {
                                self.preview = None;
                                self.error = Some(e);
                            }
                        }
                    }
                    if self.preview.is_none() {
                        if !self.text.is_empty() && ui.button("清空").clicked() {
                            self.text.clear();
                            self.error = None;
                        }
                        ui.colored_label(
                            palette.muted,
                            "在本机解析中英文指令。选择「连接管理」接入 Codex、Qwen 或 API。",
                        );
                    } else if ui.button("取消计划").clicked() {
                        self.preview = None;
                    }
                });
                if let Some(err) = &self.error {
                    ui.colored_label(palette.bad, err);
                }
                if let Some(p) = self.preview.as_mut() {
                    ui.add_space(8.);
                    theme::section(ui, "计划预览");
                    ui.horizontal_wrapped(|ui| {
                        if p.task.reference.is_none() {
                            for (stage, name) in PHASES {
                                if stage != "synth" {
                                    ui.colored_label(palette.muted, "→");
                                }
                                ui.colored_label(palette.accent, name);
                                if p.plan.target == stage {
                                    break;
                                }
                            }
                        }
                        if let Some(kind) = &p.plan.repair {
                            ui.colored_label(palette.warn, format!("副本修复 · {kind}"));
                        }
                        if p.plan.verify {
                            ui.strong(format!("联合验证 · {} 周期", p.plan.cycles));
                        }
                    });
                    ui.colored_label(
                        palette.muted,
                        format!(
                            "输入摘要 {}   ·   新建独立目录   ·   DRC / LVS / ERC 须另行授权",
                            &p.pin[..12]
                        ),
                    );
                    if p.task.local_decisions {
                        ui.label(
                            "Codex 通过本机 Qwen 逐阶段决定继续或停止。仅提供预设的阶段信息。",
                        );
                    } else if p.task.codex.is_some() {
                        ui.label("Codex 通过 MCP 调度工具。连接托管 GGUF 后可逐阶段推理。");
                    }
                    if p.task.qwen.is_some() || p.task.api.is_some() {
                        ui.colored_label(palette.muted, "本次复核内容");
                        egui::Frame::NONE
                            .fill(palette.panel)
                            .inner_margin(8)
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(p.plan.ballot()).monospace());
                            });
                    }
                    let remote = p.task.api.as_ref().is_some_and(|ep| !ep.is_local());
                    if remote {
                        ui.checkbox(
                            &mut p.task.allow_remote_ballot,
                            "仅本轮授权 API 复核上方英文摘要，可能计费",
                        );
                    }
                    start = ui
                        .add_enabled(
                            !remote || p.task.allow_remote_ballot,
                            theme::primary(ui, "开始执行"),
                        )
                        .clicked();
                }
            })
        });
        if start && let Some(p) = self.preview.take() {
            match Run::start(p, db) {
                Ok(run) => {
                    self.run = run;
                    self.select_tab(2);
                    return true;
                }
                Err(e) => self.error = Some(e),
            }
        }
        false
    }
}

#[cfg(test)]
impl Hub {
    pub(super) fn assert_team_completed(&self) {
        let report = self
            .run
            .result
            .as_ref()
            .expect("task was not started")
            .as_ref()
            .expect("agent stopped");
        assert_eq!(report["status"], "LOCAL_COMPLETE");
    }
}
