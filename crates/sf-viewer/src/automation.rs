//! Studio's local RTL workflow. Every phase receives a sealed DB revision,
//! and a new task always gets its own directory. Model review is opt-in. No signoff grants.
use crate::{egui, theme};
use egui::{RichText, Ui};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

mod hub;
mod runner;
pub(crate) fn example() -> Option<PathBuf> {
    runner::example()
}
#[cfg(test)]
mod tests;

pub(crate) enum Action {
    Project(PathBuf),
    Result { db: PathBuf, gds: PathBuf },
    Verify(PathBuf),
    OpenRtlFlow,
    OpenReview,
    OpenDb(PathBuf),
}

const LABELS: [&str; 6] = ["输入快照", "逻辑综合", "布局", "布线", "GDS", "STA 估算"];
const GOALS: [&str; 5] = ["综合", "布局", "布线", "GDS", "全部阶段"];
struct Worker {
    started: Instant,
    result: Receiver<runner::Reply>,
}

struct Job {
    project: PathBuf,
    source_db: Option<PathBuf>,
    db: PathBuf,
    // This status is replaced only after the complete transition was validated.
    status: Option<Value>,
    elapsed: Vec<Duration>,
    worker: Option<Worker>,
    automatic: bool,
    error: Option<String>,
}

impl Job {
    fn new(project: PathBuf, source_db: Option<&Path>, parent: &Path) -> Self {
        Self {
            project,
            source_db: source_db.map(Path::to_owned),
            db: runner::unique(parent).join("db"),
            status: None,
            elapsed: vec![],
            worker: None,
            automatic: false,
            error: None,
        }
    }

    fn belongs_to(&self, project: Option<&Path>, db: Option<&Path>) -> bool {
        task_matches(
            project,
            db,
            Some(&self.project),
            self.source_db.as_deref(),
            &self.db,
            None,
        )
    }

    fn count(&self) -> usize {
        self.elapsed.len()
    }

    fn total(&self) -> usize {
        if self
            .status
            .as_ref()
            .is_some_and(|s| s["timing_enabled"] == false)
        {
            5
        } else {
            6
        }
    }

    fn reached(&self, goal: usize) -> bool {
        self.count() >= self.total().min(goal + 1)
    }

    fn start(&mut self, agent: bool) {
        if self.worker.is_some() || self.error.is_some() || self.count() >= self.total() {
            return;
        }
        let db = self.db.clone();
        let project = self.project.clone();
        let previous = self.status.clone();
        let (tx, rx) = mpsc::channel();
        self.automatic = agent;
        let started = Instant::now();
        let thread = std::thread::Builder::new()
            .name("studio-workflow".into())
            .spawn(move || {
                let reply = match previous {
                    None => runner::init(&project, db.parent().expect("job directory")),
                    Some(s) => runner::step(&db, &s, agent),
                };
                let _ = tx.send(reply);
            });
        match thread {
            Ok(_) => {
                self.worker = Some(Worker {
                    started,
                    result: rx,
                })
            }
            Err(e) => self.error = Some(format!("任务启动失败  {e}")),
        }
    }

    fn poll(&mut self, goal: usize) {
        let Some(task) = &self.worker else { return };
        let result = match task.result.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("后台任务意外中断，请核对数据库版本".into()),
        };
        let elapsed = task.started.elapsed();
        self.worker = None;
        match result {
            Ok(status) => {
                self.status = Some(status);
                self.elapsed.push(elapsed);
                if self.automatic && !self.reached(goal) {
                    self.start(true);
                }
            }
            Err(e) => self.error = Some(e),
        }
    }
}

// An input project can have several independent trials. When a database is
// selected it must be the source or an actual output of this particular run.
fn task_matches(
    project: Option<&Path>,
    db: Option<&Path>,
    source_project: Option<&Path>,
    source_db: Option<&Path>,
    output: &Path,
    repaired: Option<&Path>,
) -> bool {
    if let Some(db) = db {
        return !db.as_os_str().is_empty()
            && project.zip(source_project).is_none_or(|(a, b)| a == b)
            && (Some(db) == source_db || db == output || Some(db) == repaired);
    }
    project.is_some() && project == source_project
}

pub(crate) struct Automation {
    parent: PathBuf,
    sample: Option<PathBuf>,
    goal: usize,
    job: Option<Job>,
    hub: hub::Hub,
}

impl Default for Automation {
    fn default() -> Self {
        let parent = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_DATA_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .filter(|p| p.is_absolute())
            .unwrap_or_else(std::env::temp_dir)
            .join("SiliconForge/Runs");
        Self {
            parent,
            sample: runner::example(),
            goal: GOALS.len(),
            job: None,
            hub: hub::Hub::default(),
        }
    }
}

impl Automation {
    #[cfg(test)]
    pub(crate) fn set_test_output(&mut self, parent: PathBuf) {
        self.parent = parent;
    }
    pub(crate) fn input(&self) -> Option<&Path> {
        self.hub
            .running_input()
            .or_else(|| self.job.as_ref().map(|j| j.project.as_path()))
    }
    pub(crate) fn busy(&self) -> bool {
        self.hub.busy() || self.job.as_ref().is_some_and(|j| j.worker.is_some())
    }

    pub(crate) fn output_project(&self, db: &Path) -> Option<PathBuf> {
        self.job
            .as_ref()
            .filter(|j| j.db == db && j.status.is_some())
            .map(|j| j.project.clone())
            .or_else(|| self.hub.project(db))
    }

    pub(crate) fn stop(&mut self) {
        self.pause();
        self.hub.stop();
    }
    pub(crate) fn pause(&mut self) {
        self.hub.pause();
        if let Some(j) = &mut self.job {
            j.automatic = false;
        }
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        if let Some(j) = &mut self.job {
            j.poll(self.goal);
        }
        self.hub.poll();
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    pub(crate) fn layout_links(&mut self, ui: &mut Ui) -> Option<Action> {
        self.hub.layout_links(ui, self.busy())
    }
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        project: Option<&Path>,
        db: Option<&Path>,
        agent_mode: bool,
    ) -> Option<Action> {
        if !agent_mode {
            self.pause();
        }
        let mut action = None;
        let busy = self.busy();
        let input = if project.is_none() && db.is_none() {
            self.sample.clone()
        } else {
            project.map(Path::to_owned)
        };
        let bound = self
            .job
            .as_ref()
            .is_some_and(|j| j.belongs_to(input.as_deref(), db));
        if agent_mode {
            if let Some(result) = self.hub.tabs(ui, db, busy) {
                return result;
            }
        } else {
            ui.label("每次执行一个阶段。检查本轮数据库后，可继续下一步或切换到 Agent 模式。");
        }
        let palette = theme::palette(ui);
        ui.add_space(4.);
        theme::section(ui, "工程与输出");
        ui.horizontal_wrapped(|ui| {
            field_name(ui, "RTL 工程");
            ui.add_enabled_ui(!busy, |ui| {
                if ui.button("选择工程…").clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .add_filter("SiliconForge project", &["json"])
                        .pick_file()
                {
                    action = Some(Action::Project(p));
                }
                if let Some(p) = &self.sample
                    && project != Some(p)
                    && ui.button("载入示例").clicked()
                {
                    action = Some(Action::Project(p.clone()));
                }
            });
            if let Some(p) = db
                && ui.button("查看已有数据库").clicked()
            {
                action = Some(Action::OpenDb(p.to_owned()));
            }
            if let Some(p) = &input {
                if project.is_none() {
                    ui.colored_label(palette.warn, "将使用随附示例");
                }
                path_label(ui, p);
            } else if db.is_some() {
                ui.colored_label(palette.warn, "数据库未关联 RTL。请选择原工程或载入示例。");
            } else {
                ui.colored_label(palette.warn, "请选择 RTL 工程的 project.json。");
            }
        });
        ui.horizontal_wrapped(|ui| {
            field_name(ui, "新任务输出");
            if ui
                .add_enabled(!busy, egui::Button::new("选择目录…"))
                .clicked()
                && let Some(p) = rfd::FileDialog::new().pick_folder()
            {
                self.parent = p;
            }
            ui.colored_label(palette.muted, "新建独立子目录");
            path_label(ui, &self.parent);
        });
        ui.add_space(8.);
        if agent_mode {
            if self.hub.plan(ui, input.as_deref(), db, &self.parent, busy) {
                if project.is_none() {
                    action = input.clone().map(Action::Project);
                }
                return action;
            }
            if self.hub.engaged() {
                return action;
            }
            ui.add_space(8.);
            theme::section(ui, "快捷运行");
            ui.horizontal_wrapped(|ui| {
                field_name(ui, "运行至");
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (i, label) in GOALS.iter().enumerate().rev() {
                            if theme::tab(ui, self.goal == i + 1, *label).clicked() {
                                self.goal = i + 1;
                            }
                        }
                    });
                });
            });
        }
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            if busy {
                ui.spinner();
                if self.hub.busy() {
                    ui.label("Agent 中心正在工作，请在运行记录查看。");
                }
                if let Some(job) = &self.job
                    && let Some(worker) = &job.worker
                {
                    ui.colored_label(
                        theme::palette(ui).accent,
                        format!(
                            "正在执行 {}   {:.1} s",
                            LABELS[job.count()],
                            worker.started.elapsed().as_secs_f32()
                        ),
                    );
                    if job.automatic {
                        if ui.button("本阶段后暂停").clicked() {
                            self.pause();
                        }
                    } else {
                        ui.weak("本阶段结束后暂停");
                    }
                }
                return;
            }
            let goal = if agent_mode { self.goal } else { GOALS.len() };
            let resumable = bound
                && self
                    .job
                    .as_ref()
                    .is_some_and(|j| j.error.is_none() && !j.reached(goal));
            let label = if !agent_mode {
                if !bound || resumable {
                    "执行下一阶段"
                } else {
                    "新一轮 · 执行输入快照"
                }
            } else if resumable {
                "继续运行"
            } else if goal == GOALS.len() {
                "运行全部阶段"
            } else {
                "运行至所选阶段"
            };
            let button = if agent_mode {
                field_name(ui, "本地预设");
                egui::Button::new(label)
            } else {
                theme::primary(ui, label)
            };
            let start = ui.add_enabled(input.is_some(), button).clicked();
            let fresh = resumable && ui.button("另起一轮").clicked();
            if (start || fresh)
                && let Some(p) = input.as_ref()
            {
                if fresh || !resumable {
                    self.job = Some(Job::new(p.clone(), db, &self.parent));
                    if project.is_none() {
                        action = Some(Action::Project(p.clone()));
                    }
                }
                if let Some(j) = &mut self.job {
                    j.start(agent_mode);
                }
                ui.ctx().request_repaint();
            }
            if resumable {
                ui.weak("继续使用本轮快照和目录");
            } else if self.job.is_some() {
                ui.weak("新一轮将创建独立快照");
            } else if agent_mode {
                ui.colored_label(palette.muted, "直接执行选定阶段，不调用模型。");
            }
        });
        ui.add_space(8.);
        if let Some(j) = &self.job {
            ui.separator();
            ui.vertical(|ui| {
                if !j.belongs_to(input.as_deref(), db) {
                    ui.colored_label(theme::palette(ui).warn, "下列任务属于另一工程或设计库");
                    path_label(ui, &j.project);
                    if ui.button("切回任务工程").clicked() {
                        action = Some(Action::Project(j.project.clone()));
                    }
                }
                if let Some(a) = progress(ui, j) {
                    action = Some(a);
                }
            });
        }
        ui.add_space(8.);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.busy(), egui::Button::new("物理验证配置…"))
                .clicked()
            {
                action = Some(Action::OpenRtlFlow);
            }
            if ui.button("人工复核…").clicked() {
                action = Some(Action::OpenReview);
            }
            ui.colored_label(
                palette.muted,
                "仅打开本地工具。DRC、LVS、ERC 需另行配置和授权。",
            );
        });
        ui.colored_label(palette.muted, "STA 仅为布线后估算，不能用于签核。");
        action
    }
}

fn field_name(ui: &mut Ui, label: &str) {
    ui.allocate_ui_with_layout(
        egui::vec2(92., ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(92.);
            ui.colored_label(theme::palette(ui).muted, label);
        },
    );
}

fn path_label(ui: &mut Ui, path: &Path) {
    let p = path.display().to_string();
    // A whole path stays copyable when an input strip is too short for it.
    let width = ui.available_size_before_wrap().x;
    if ui.layout().main_wrap && width < 112. {
        ui.end_row();
    }
    ui.allocate_ui_with_layout(
        egui::vec2(
            ui.available_size_before_wrap().x.max(40.),
            ui.spacing().interact_size.y,
        ),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let label = egui::Label::new(
                RichText::new(&p)
                    .monospace()
                    .color(theme::palette(ui).muted),
            )
            .truncate()
            .sense(egui::Sense::click());
            if ui
                .add(label)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{p}\n点击路径复制"))
                .clicked()
            {
                ui.ctx().copy_text(p);
            }
        },
    );
}

fn progress(ui: &mut Ui, job: &Job) -> Option<Action> {
    let mut action = None;
    let idle = job.worker.is_none();
    let complete = job.count() == job.total();
    let failed = job.error.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.strong("本轮进度");
        if failed {
            ui.colored_label(theme::palette(ui).bad, "已停止");
        } else if complete {
            ui.colored_label(theme::palette(ui).good, "本地流程已结束");
        } else if idle {
            ui.colored_label(theme::palette(ui).warn, "等待继续");
        }
        if let Some(s) = &job.status {
            ui.label(format!(
                "{}   r{}   {}/{} 阶段",
                s["top"].as_str().unwrap_or(""),
                s["revision"],
                job.count(),
                job.total()
            ));
        }
    });
    path_label(ui, &job.db);
    ui.horizontal_wrapped(|ui| {
        for (i, title) in LABELS.iter().enumerate().take(job.total()) {
            let color = if i < job.count() {
                theme::palette(ui).good
            } else if i == job.count() && failed {
                theme::palette(ui).bad
            } else if i == job.count() && !idle {
                theme::palette(ui).warn
            } else {
                theme::palette(ui).muted
            };
            ui.colored_label(color, format!("{:02}  {title}", i + 1));
        }
    });
    if let Some(err) = &job.error {
        ui.colored_label(
            theme::palette(ui).bad,
            format!("{}失败  {err}", LABELS[job.count()]),
        );
    }
    let status = job.status.as_ref()?;
    if status["timing_enabled"] == false {
        ui.weak("工程未配置时序输入，本轮不执行 STA。");
    } else if let Some(result) = status["timing"]["status"].as_str() {
        let t = &status["timing"];
        ui.colored_label(
            if result == "PASS" {
                theme::palette(ui).good
            } else {
                theme::palette(ui).warn
            },
            format!(
                "STA 估算  {result}    Setup WNS  {:.4} ns    Hold WNS  {:.4} ns",
                t["setup"]["wns_ns"].as_f64().unwrap_or_default(),
                t["hold"]["wns_ns"].as_f64().unwrap_or_default()
            ),
        );
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(idle, egui::Button::new("查看本轮数据库"))
            .clicked()
        {
            action = Some(Action::OpenDb(job.db.clone()));
        }
        if job.count() >= 5
            && ui
                .add_enabled(idle, egui::Button::new("打开本轮 GDS"))
                .clicked()
        {
            action = Some(Action::Result {
                db: job.db.clone(),
                gds: job.db.join("r4/artifacts/layout.gds"),
            });
        }
        if job.count() >= 5
            && ui
                .add_enabled(idle, egui::Button::new("验证本轮版图"))
                .clicked()
        {
            action = Some(Action::Verify(job.db.clone()));
        }
    });
    egui::CollapsingHeader::new("阶段日志与版本")
        .default_open(true)
        .show(ui, |ui| {
            for (i, time) in job.elapsed.iter().enumerate() {
                let row = &status["history"][i];
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(theme::palette(ui).accent, format!("r{i}   {}", LABELS[i]));
                    ui.label(format!(
                        "{}    {:.2} s",
                        row["actor"].as_str().unwrap_or(""),
                        time.as_secs_f32()
                    ));
                    if let Some(n) = row["objects"].as_u64() {
                        ui.weak(format!("{n} 个对象"));
                    }
                    if let Some(v) = row["head"].as_str() {
                        ui.weak(format!("HEAD  {}", &v[..10])).on_hover_text(v);
                    }
                });
            }
        });
    action
}
