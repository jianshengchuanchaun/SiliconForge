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
}
pub(crate) enum Action {
    Project(PathBuf),
    OpenDb,
    OpenLayout,
    Run,
    Trace(String),
}

const BLUE: Color32 = Color32::from_rgb(113, 182, 252);
const WARN: Color32 = Color32::from_rgb(249, 193, 112);
const PANE: Color32 = Color32::from_rgb(21, 30, 43);
const STROKE: Color32 = Color32::from_rgb(51, 66, 85);

#[derive(Default)]
struct Controls {
    logic: logic::Checks,
    gate: String,
    cell: String,
    row: Option<i64>,
    placement_map: Option<egui::TextureHandle>,
    signal: String,
    branch: String,
    branch_type: usize,
    mode: usize,
    corner: usize,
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
    pub(crate) fn saving(&self) -> bool {
        self.saving.is_some()
    }
    fn reload(&mut self, ctx: &egui::Context, project: Option<&Path>, db: Option<&Path>) {
        if self.dirty
            && let Some(d) = self.loaded.as_ref()
        {
            self.parked.insert(
                (d.inputs.root.clone(), d.inputs.sha.clone()),
                std::mem::take(&mut self.draft),
            );
        }
        self.dirty = false;
        self.project = project.map(Path::to_path_buf);
        self.db = db.map(Path::to_path_buf);
        self.loaded = None;
        self.pending = None;
        self.saving = None;
        self.form = Controls::default();
        self.error.clear();
        if project.is_some() || db.is_some() {
            let (p, d) = (self.project.clone(), self.db.clone());
            self.pending = Some(job(ctx, move || data::load(p.as_deref(), d.as_deref())));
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
                            crate::theme::color(ui, BLUE),
                            format!("实现数据  r{}", d.results.revision),
                        )
                        .on_hover_text("显示已读取的实现阶段。验证报告在物理验证页面查看。");
                    } else {
                        ui.colored_label(crate::theme::color(ui, MUTED), "输入工程");
                    }
                }
                if ui
                    .add_enabled(
                        (project.is_some() || db.is_some()) && !self.dirty,
                        egui::Button::new("刷新"),
                    )
                    .clicked()
                {
                    self.reload(ui.ctx(), project, db);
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
                if ui
                    .add_enabled(stream, egui::Button::new("查看版图"))
                    .clicked()
                {
                    action = Some(Action::OpenLayout);
                }
                if ui
                    .add_enabled(
                        project.is_some() && !self.dirty && self.loaded.is_some(),
                        egui::Button::new(
                            RichText::new("运行流程").color(crate::theme::color(ui, ACCENT)),
                        ),
                    )
                    .clicked()
                {
                    action = Some(Action::Run);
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
        } else {
            ui.label(
                RichText::new("工程输入受保护  ·  修改仅保存在草稿中，另存副本后切换到新工程。")
                    .small()
                    .color(crate::theme::color(ui, MUTED)),
            );
        }
        ui.add_space(7.);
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
            ui.spacing_mut().item_spacing = egui::vec2(8., 7.);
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
                        Module::Timing => view.timing(ui, &d.results, &mut action),
                    }
                });
        });
        action
    }
}
