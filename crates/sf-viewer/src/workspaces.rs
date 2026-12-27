//! Engineer workspaces share a pinned project and a read-only implementation.
//! The only edit transaction writes a separate project into a new directory.
use crate::{ACCENT, MUTED};
use eframe::egui::{self, Color32, RichText, Ui};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

pub(crate) mod data;
pub(crate) use pages::ChatAction;
mod logic;
mod pages;
#[cfg(test)]
mod tests;
use data::{Draft, Inputs, Loaded, Results};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Module {
    Rtl,
    Synthesis,
    Floorplan,
    Placement,
    Cts,
    Routing,
    Timing,
    Verification,
}
pub(crate) enum Action {
    Project(PathBuf),
    OpenDb,
    OpenLayout,
    Run,
    Trace(String),
    JumpRtl,
    JumpLayout(String),
}

const BLUE: Color32 = Color32::from_rgb(113, 182, 252);
const WARN: Color32 = Color32::from_rgb(249, 193, 112);
const STROKE: Color32 = Color32::from_rgb(51, 66, 85);

enum TimingTarget {
    Comparison,
    Path,
}
/// Exact STA selection carried across views. The report is recovered from the
/// pinned DB at trace time, never inferred from text in the conversation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TimingSelection {
    pub head: String,
    pub gds_sha256: String,
    pub timing_sha256: String,
    pub post: bool,
    pub hold: bool,
    pub corner: String,
    pub condition: String,
    pub startpoint: String,
    pub endpoint: String,
    pub wns_ns: f64,
    pub nodes: Vec<(String, String)>,
}
#[derive(Default)]
struct Controls {
    logic: logic::Checks,
    gate: String,
    cell: String,
    row: Option<i64>,
    placement_map: Option<(bool, egui::TextureHandle)>,
    signal: String,
    branch: String,
    branch_type: usize,
    mode: usize,
    corner: usize,
    post_fill: Option<bool>,
    reveal: Option<TimingTarget>,
    endpoint: String,
    violations_only: bool,
    outline: Option<(usize, usize)>,
    rtl_index: Vec<(String, usize, usize)>,
    gate_filter: pages::Filter,
    cell_filter: pages::Filter,
    net_filter: pages::Filter,
    tree_filter: pages::Filter,
    path_filter: pages::Filter,
}
type Reply<T> = Receiver<Result<T, String>>;

#[derive(Default)]
pub(crate) struct Workspaces {
    project: Option<PathBuf>,
    db: Option<PathBuf>,
    project_pin: Option<String>,
    snapshot_head: Option<String>,
    refreshed: bool,
    pending: Option<Reply<Loaded>>,
    saving: Option<Reply<PathBuf>>,
    loaded: Option<Loaded>,
    draft: Draft,
    dirty: bool,
    parked: std::collections::BTreeMap<(PathBuf, String), Draft>,
    form: Controls,
    error: String,
}

fn job<T: Send + 'static>(
    ctx: &egui::Context,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Reply<T> {
    let (ctx, (tx, rx)) = (ctx.clone(), mpsc::channel());
    std::thread::spawn(move || {
        let _ = tx.send(f());
        ctx.request_repaint();
    });
    rx
}
fn poll<T>(rx: &mut Option<Reply<T>>, ctx: &egui::Context) -> Option<Result<T, String>> {
    let result = match rx.as_ref()?.try_recv() {
        Ok(v) => v,
        Err(TryRecvError::Empty) => {
            ctx.request_repaint_after(Duration::from_millis(120));
            return None;
        }
        Err(TryRecvError::Disconnected) => Err("后台任务意外退出，请重新加载".into()),
    };
    *rx = None;
    Some(result)
}
impl Workspaces {
    pub(crate) fn has_drafts(&self) -> bool {
        self.dirty || !self.parked.is_empty()
    }
    pub(crate) fn chat_loading(&self) -> bool {
        self.pending.is_some()
    }
    pub(crate) fn saving(&self) -> bool {
        self.saving.is_some()
    }
    pub(crate) fn bind_project(&mut self, project: Option<&crate::recent::Project>) {
        self.reset_inputs();
        self.project_pin = project.and_then(|p| p.project_sha256.clone());
        self.snapshot_head = project.and_then(|p| p.snapshot_head.clone());
        self.refreshed = false;
    }
    pub(crate) fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.refreshed)
    }
    fn reset_inputs(&mut self) {
        if self.dirty
            && let Some(d) = self.loaded.as_ref()
        {
            self.parked.insert(
                (d.inputs.root.clone(), d.inputs.sha.clone()),
                std::mem::take(&mut self.draft),
            );
        }
        self.dirty = false;
        self.project = None;
        self.db = None;
        self.loaded = None;
        self.pending = None;
        // An old copy operation may finish, but its callback must not open
        // another project after the user has rebound the workspace.
        self.saving = None;
        self.draft = Draft::default();
        self.form = Controls::default();
        self.error.clear();
    }
    fn reload(&mut self, ctx: &egui::Context, project: Option<&Path>, db: Option<&Path>) {
        self.reset_inputs();
        self.project = project.map(Path::to_path_buf);
        self.db = db.map(Path::to_path_buf);
        if project.is_some() || db.is_some() {
            let (p, d) = (self.project.clone(), self.db.clone());
            let (pin, head) = (self.project_pin.clone(), self.snapshot_head.clone());
            self.pending = Some(job(ctx, move || {
                let loaded = data::load(p.as_deref(), d.as_deref())?;
                loaded.confirm_source(
                    p.as_deref(),
                    d.as_deref(),
                    pin.as_deref(),
                    head.as_deref(),
                )?;
                Ok(loaded)
            }));
        }
    }
    fn save(&mut self, ctx: &egui::Context) {
        let Some(data) = self.loaded.as_ref() else {
            return;
        };
        let Some(dest) = rfd::FileDialog::new()
            .set_title("新建工程文件夹 · 输入未使用的目录名")
            .set_file_name("design-copy")
            .save_file()
        else {
            return;
        };
        let (src, draft) = (data.inputs.clone(), self.draft.clone());
        self.error.clear();
        self.saving = Some(job(ctx, move || src.save(&dest, &draft)));
    }
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        module: Module,
        project: Option<&Path>,
        db: Option<&Path>,
    ) -> Option<Action> {
        if self.project.as_deref() != project || self.db.as_deref() != db {
            self.reload(ui.ctx(), project, db);
        }
        if let Some(response) = poll(&mut self.pending, ui.ctx()) {
            match response {
                Ok(d) => {
                    self.draft = Draft::new(&d.inputs);
                    if let Some(draft) = self
                        .parked
                        .remove(&(d.inputs.root.clone(), d.inputs.sha.clone()))
                    {
                        self.draft = draft;
                        self.dirty = true;
                    }
                    self.loaded = Some(d);
                }
                Err(e) => self.error = e,
            }
        }
        if let Some(response) = poll(&mut self.saving, ui.ctx()) {
            match response {
                Ok(p) => {
                    self.dirty = false;
                    return Some(Action::Project(p));
                }
                Err(e) => self.error = e,
            }
        }
        let mut action = None;
        let busy = self.pending.is_some() || self.saving.is_some();
        let has_db = self.loaded.as_ref().is_some_and(|d| d.db_error.is_none()) && db.is_some();
        let stream = has_db
            && self
                .loaded
                .as_ref()
                .is_some_and(|d| d.results.revision >= 4);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(d) = &self.loaded {
                    if has_db {
                        ui.colored_label(
                            crate::theme::palette(ui).text,
                            RichText::new(format!("实现数据  r{}", d.results.revision)).strong(),
                        )
                        .on_hover_text("显示已读取的实现阶段。验证报告在物理验证页面查看。");
                    } else {
                        ui.colored_label(crate::theme::color(ui, MUTED), "输入工程");
                    }
                }
                ui.separator();
                if ui
                    .add_enabled(
                        (project.is_some() || db.is_some()) && !self.dirty,
                        egui::Button::new("刷新"),
                    )
                    .on_hover_text("重新读取工程，清空旧对话和未提交计划，保留未发送的文字")
                    .clicked()
                {
                    self.reload(ui.ctx(), project, db);
                    self.refreshed = true;
                }
                if ui
                    .add_enabled(self.loaded.is_some(), egui::Button::new("另存工程副本…"))
                    .on_hover_text("新建独立目录，复制 RTL、工艺、库与约束并重算输入摘要")
                    .clicked()
                {
                    self.save(ui.ctx());
                }
                if self.dirty
                    && ui.button("放弃修改").clicked()
                    && let Some(d) = self.loaded.as_ref()
                {
                    self.draft = Draft::new(&d.inputs);
                    self.dirty = false;
                    self.form.outline = None;
                    self.form.rtl_index.clear();
                    self.error.clear();
                }
                if ui
                    .add_enabled(has_db, egui::Button::new("设计库"))
                    .clicked()
                {
                    action = Some(Action::OpenDb);
                }
                if module != Module::Verification
                    && ui
                        .add_enabled(stream, egui::Button::new("查看版图"))
                        .clicked()
                {
                    action = Some(Action::OpenLayout);
                }
                if ui
                    .add_enabled(
                        project.is_some() && !self.dirty && self.loaded.is_some(),
                        if module == Module::Verification {
                            egui::Button::new("运行流程")
                        } else {
                            crate::theme::primary(ui, "运行流程")
                        },
                    )
                    .clicked()
                {
                    action = Some(Action::Run);
                }
                if !self.dirty && self.loaded.is_some() {
                    let text = if ui.available_size_before_wrap().x < 114. {
                        "副本编辑"
                    } else {
                        "受保护 · 副本编辑"
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(text)
                                .small()
                                .color(crate::theme::color(ui, MUTED)),
                        )
                        .extend(),
                    )
                    .on_hover_text("工程输入受保护，修改仅保存在草稿中，另存副本后切换到新工程。");
                }
            })
        });
        if !self.error.is_empty() {
            ui.colored_label(crate::theme::color(ui, WARN), &self.error);
        }
        if self.pending.is_some() || self.saving.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if self.saving.is_some() {
                    "正在写入独立副本…"
                } else {
                    "正在读取工程与阶段数据…"
                });
            });
            return action;
        }
        let Some(d) = &self.loaded else {
            ui.add_space(18.0);
            if self.error.is_empty() {
                ui.label("请选择数字工程 project.json，或从工作台进入带有 RTL 输入的最近工程。");
            }
            return action;
        };
        if let Some(error) = &d.db_error {
            ui.colored_label(
                crate::theme::color(ui, WARN),
                format!("未加载实现数据  {error}"),
            );
        }
        ui.add_space(6.);
        if self.dirty {
            ui.colored_label(
                crate::theme::color(ui,WARN),
                "未保存草稿   ·   请另存工程副本后运行。关闭 Studio 会丢弃草稿，已有结果仍对应原工程。",
            );
            ui.add_space(7.);
        }
        if module == Module::Verification {
            let view = &mut self.form;
            view.logic
                .show(ui, module, d, db, &self.draft.rtl, self.dirty);
            if let Some(location) = view.logic.take_location() {
                return Some(location.action(&mut view.outline, &self.draft.rtl));
            }
            return action;
        }
        let ctx_key = (
            module as u8,
            &d.inputs.root,
            d.inputs.sha.as_str(),
            d.results.revision,
        );
        let view = &mut self.form;
        let draft = &mut self.draft;
        let dirty = &mut self.dirty;
        ui.push_id(ctx_key, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6., 5.);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().max(0.));
                    view.logic.show(ui, module, d, db, &draft.rtl, *dirty);
                    match module {
                        Module::Rtl => view.rtl(ui, &d.inputs, draft, dirty),
                        Module::Synthesis => view.synthesis(ui, &d.inputs, &d.results, &mut action),
                        Module::Floorplan => view.floorplan(ui, &d.inputs, draft, dirty),
                        Module::Placement => view.placement(ui, &d.results, &mut action),
                        Module::Cts => view.clock(ui, &d.results, draft, dirty, &mut action),
                        Module::Routing => {
                            view.routing(ui, &d.inputs, &d.results, draft, dirty, &mut action)
                        }
                        Module::Verification => unreachable!(),
                        Module::Timing => view.timing(ui, &d.results, &mut action),
                    }
                });
        });
        if let Some(location) = self.form.logic.take_location() {
            return Some(location.action(&mut self.form.outline, &self.draft.rtl));
        }
        action
    }
}
