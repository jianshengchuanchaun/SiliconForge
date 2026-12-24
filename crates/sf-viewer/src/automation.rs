//! Studio's local RTL workflow. Every phase receives a sealed DB revision,
//! and a new task always gets its own directory. No signoff or network calls.
use crate::{ACCENT, MUTED, egui};
use egui::{Color32, RichText, Ui};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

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
const WARN: Color32 = Color32::from_rgb(243, 191, 102);
const ERROR: Color32 = Color32::from_rgb(255, 146, 132);

struct Worker {
    started: Instant,
    result: Receiver<runner::Reply>,
}

struct Job {
    project: PathBuf,
    db: PathBuf,
    // This status is replaced only after the complete transition was validated.
    status: Option<Value>,
    elapsed: Vec<Duration>,
    worker: Option<Worker>,
    automatic: bool,
    error: Option<String>,
}

impl Job {
    fn new(project: PathBuf, parent: &Path) -> Self {
        Self {
            project,
            db: runner::unique(parent).join("db"),
            status: None,
            elapsed: vec![],
            worker: None,
            automatic: false,
            error: None,
        }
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

pub(crate) struct Automation {
    parent: PathBuf,
    sample: Option<PathBuf>,
    goal: usize,
    job: Option<Job>,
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
        }
    }
}

impl Automation {
    #[cfg(test)]
    pub(crate) fn set_test_output(&mut self, parent: PathBuf) {
        self.parent = parent;
    }
    pub(crate) fn input(&self) -> Option<&Path> {
        self.job.as_ref().map(|j| j.project.as_path())
    }
    pub(crate) fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.worker.is_some())
    }

    pub(crate) fn output_project(&self, db: &Path) -> Option<PathBuf> {
        self.job
            .as_ref()
            .filter(|j| j.db == db && j.status.is_some())
            .map(|j| j.project.clone())
    }

    pub(crate) fn pause(&mut self) {
        if let Some(j) = &mut self.job {
            j.automatic = false;
        }
    }

    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        if let Some(j) = &mut self.job {
            j.poll(self.goal);
        }
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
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
            .is_some_and(|j| Some(&j.project) == input.as_ref());
        ui.label(if agent_mode {
            "保存输入快照后，按目标自动串联本地模块。每阶段只授权一次 MCP 调用，出错即停。"
        } else {
            "每次执行一个阶段。检查本轮数据库后，可继续下一步或切换到 Agent 模式。"
        });
        ui.add_space(5.);
        panel(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("RTL 工程");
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
            });
            if let Some(p) = &input {
                if project.is_none() {
                    ui.colored_label(
                        crate::theme::color(ui, WARN),
                        "尚未选择 RTL 工程。点击运行将使用随附示例。",
                    );
                }
                path_label(ui, p);
            } else if db.is_some() {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    "当前数据库未关联 RTL。请选择原工程，或手动载入示例。",
                );
            } else {
                ui.colored_label(
                    crate::theme::color(ui, WARN),
                    "请选择 RTL 工程的 project.json。",
                );
            }
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui| {
                ui.strong("新任务输出");
                if ui
                    .add_enabled(!busy, egui::Button::new("选择目录…"))
                    .clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.parent = p;
                }
                ui.weak("每轮新建子目录，保留原始文件");
            });
            path_label(ui, &self.parent);
        });
        ui.add_space(8.);
        if agent_mode {
            ui.horizontal_wrapped(|ui| {
                ui.label("运行至");
                for (i, label) in GOALS.iter().enumerate().rev() {
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(*label).selected(self.goal == i + 1),
                        )
                        .clicked()
                    {
                        self.goal = i + 1;
                    }
                }
            });
            ui.weak("采用预设规则，不解释自然语言。全部阶段将按工程配置决定是否运行 STA。");
        }
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if busy {
                ui.spinner();
                if let Some(job) = &self.job
                    && let Some(worker) = &job.worker
                {
                    ui.colored_label(
                        crate::theme::color(ui, ACCENT),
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
            let button = egui::Button::new(
                RichText::new(label)
                    .strong()
                    .color(Color32::from_rgb(12, 37, 44)),
            )
            .fill(ACCENT)
            .min_size(egui::vec2(144., 33.));
            let start = ui.add_enabled(input.is_some(), button).clicked();
            let fresh = resumable && ui.button("另起一轮").clicked();
            if (start || fresh)
                && let Some(p) = input.as_ref()
            {
                if fresh || !resumable {
                    self.job = Some(Job::new(p.clone(), &self.parent));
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
            }
        });
        ui.add_space(8.);
        if let Some(j) = &self.job {
            panel(ui, |ui| {
                if input.as_ref() != Some(&j.project) {
                    ui.colored_label(crate::theme::color(ui, WARN), "下列任务属于另一工程");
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
            ui.weak("打开当前工程的工具窗口，不会提交验证。");
        });
        ui.weak("DRC、LVS、ERC 需单独配置与授权。STA 仅为布线后估算，不能用作签核。");
        action
    }
}

fn panel(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(crate::theme::color(ui, Color32::from_rgb(20, 32, 46)))
        .stroke(egui::Stroke::new(
            1_f32,
            crate::theme::color(ui, Color32::from_rgb(44, 63, 82)),
        ))
        .inner_margin(12)
        .corner_radius(8)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        });
}

fn path_label(ui: &mut Ui, path: &Path) {
    let p = path.display().to_string();
    if ui
        .add(
            egui::Label::new(
                RichText::new(&p)
                    .small()
                    .color(crate::theme::color(ui, MUTED)),
            )
            .truncate()
            .sense(egui::Sense::click()),
        )
        .on_hover_text(format!("{p}\n点击路径复制"))
        .clicked()
    {
        ui.ctx().copy_text(p);
    }
}

fn progress(ui: &mut Ui, job: &Job) -> Option<Action> {
    let mut action = None;
    let idle = job.worker.is_none();
    let complete = job.count() == job.total();
    let failed = job.error.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.strong("本轮进度");
        if failed {
            ui.colored_label(crate::theme::color(ui, ERROR), "已停止");
        } else if complete {
            ui.colored_label(crate::theme::color(ui, ACCENT), "本地流程已结束");
        } else if idle {
            ui.colored_label(crate::theme::color(ui, WARN), "等待继续");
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
                crate::theme::color(ui, ACCENT)
            } else if i == job.count() && failed {
                crate::theme::color(ui, ERROR)
            } else if i == job.count() && !idle {
                crate::theme::color(ui, WARN)
            } else {
                crate::theme::color(ui, MUTED)
            };
            ui.colored_label(color, format!("{:02}  {title}", i + 1));
        }
    });
    if let Some(err) = &job.error {
        ui.colored_label(
            crate::theme::color(ui, ERROR),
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
                crate::theme::color(ui, ACCENT)
            } else {
                crate::theme::color(ui, WARN)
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
                    ui.colored_label(
                        crate::theme::color(ui, ACCENT),
                        format!("r{i}   {}", LABELS[i]),
                    );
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
