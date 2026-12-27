//! A read-only, modeless comparison window for a pair of verified revisions.
use crate::{scene::Camera, theme};
use eframe::egui::{self, Color32, Context, Ui, vec2};
use serde_json::Value;
use sf_agent::layout_diff::{self, Bounds, Change, Diff};
use std::{
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

mod canvas;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Dialog {
    open: bool,
    candidate: String,
    pending: Option<Pending>,
    error: String,
    view: Option<View>,
}
struct Pending {
    rx: mpsc::Receiver<Result<Diff, String>>,
    start: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    Base,
    #[default]
    Overlay,
    New,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Group {
    #[default]
    Net,
    Cell,
    Site,
}
impl Group {
    fn for_change(d: &Change) -> Self {
        if d.placement.is_none() {
            Self::Net
        } else if d.id.starts_with("inst:") {
            Self::Cell
        } else {
            Self::Site
        }
    }
}

struct View {
    data: Diff,
    camera: Camera,
    query: String,
    index: Vec<usize>,
    selected: Option<usize>,
    scroll_to: Option<usize>,
    fit: Option<Bounds>,
    mode: Mode,
    group: Group,
    swaps: bool,
    list_only: bool,
}

impl Dialog {
    /// Caller supplies the baseline and candidate rows from the rechecked
    /// hold report. Dropping a receiver cannot deliver stale results.
    pub(super) fn open(&mut self, db: &Path, other: &Path, base: &Value, row: &Value) {
        let key = |r: &Value, k: &str| r[k].as_str().unwrap_or_default().to_owned();
        let pins = |r: &Value| {
            (
                key(r, "head"),
                key(r, "checked_sha256"),
                key(r, "layout_sha256"),
            )
        };
        let (before, after) = (pins(base), pins(row));
        let (a, b) = (db.to_owned(), other.to_owned());
        *self = Self {
            open: true,
            candidate: key(row, "id").to_uppercase(),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let launch = std::thread::Builder::new()
            .name("studio-layout-diff".to_owned())
            .spawn(move || {
                let result = layout_diff::compare(&a, &before.0, &before.1, &b, &after.0, &after.1)
                    .and_then(|d| {
                        if d.base.layout_sha256 != before.2 || d.candidate.layout_sha256 != after.2
                        {
                            return Err("布线版本与复核报告不符，请重新复核。".into());
                        }
                        Ok(d)
                    });
                let _ = tx.send(result);
            });
        match launch {
            Ok(_) => {
                self.pending = Some(Pending {
                    rx,
                    start: Instant::now(),
                })
            }
            Err(e) => self.error = e.to_string(),
        }
    }

    pub(super) fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        if let Some(job) = &self.pending {
            match job.rx.try_recv() {
                Ok(reply) => {
                    self.pending = None;
                    match reply {
                        Ok(d) => self.view = Some(View::new(d)),
                        Err(e) => self.error = e,
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.error = "版图对比线程意外结束。".into();
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(80))
                }
            }
        }
        let limit = ctx
            .data(|d| d.get_temp::<egui::Rect>(egui::Id::new("sf.chat.bounds")))
            .unwrap_or_else(|| ctx.screen_rect());
        let size = (limit.size() - vec2(76., 132.)).clamp(vec2(280., 275.), vec2(1190., 740.));
        let title = format!("版图差异    ·    原版与方案 {}", self.candidate);
        theme::tool_window(ctx, "sf.verified.layout.diff", &title)
            .open(&mut self.open)
            .default_size(size)
            .default_pos(limit.center() - size * 0.5 - vec2(12., 25.))
            .min_size(vec2(280., 270.))
            .hscroll(false)
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(job) = &self.pending {
                    ui.set_min_size(ui.available_size());
                    ui.centered_and_justified(|ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spinner();
                            ui.label(format!(
                                "正在核验两份 GDS 的布线和实例…    {} s",
                                job.start.elapsed().as_secs()
                            ));
                        });
                    });
                } else if let Some(view) = &mut self.view {
                    view.show(ui);
                } else {
                    ui.colored_label(ui.visuals().error_fg_color, "无法比较这两份版图");
                    ui.label(&self.error);
                    ui.weak("请检查工程修订与受检 GDS 是否匹配，再重新打开对比。");
                }
            });
        if !self.open {
            *self = Self::default();
        }
    }
}

fn join([l, b, r, t]: Bounds, [x, y, m, n]: Bounds) -> Bounds {
    [l.min(x), b.min(y), r.max(m), t.max(n)]
}
fn colors(dark: bool) -> [Color32; 2] {
    if dark {
        [
            Color32::from_rgb(108, 186, 255),
            Color32::from_rgb(255, 138, 191),
        ]
    } else {
        [
            Color32::from_rgb(43, 112, 182),
            Color32::from_rgb(202, 54, 125),
        ]
    }
}
fn footprint(d: &Change) -> Bounds {
    d.removed
        .iter()
        .chain(&d.added)
        .map(|m| m.rect)
        .reduce(join)
        .expect("A change has at least one mark")
}

impl View {
    fn new(data: Diff) -> Self {
        let fit = Some(join(data.base.die, data.candidate.die));
        Self {
            fit,
            index: data
                .changes
                .iter()
                .enumerate()
                .filter_map(|(i, c)| c.placement.is_none().then_some(i))
                .collect(),
            data,
            camera: Camera::default(),
            query: String::new(),
            selected: None,
            scroll_to: None,
            mode: Mode::Overlay,
            group: Group::Net,
            swaps: false,
            list_only: false,
        }
    }
    fn filter(&mut self) {
        let needle = self.query.trim().to_ascii_lowercase();
        self.index = self
            .data
            .changes
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                Group::for_change(d) == self.group
                    && (!self.swaps || d.active_swap)
                    && (needle.is_empty() || d.id.to_ascii_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        self.scroll_to = Some(0);
        if self.selected.is_some_and(|i| !self.index.contains(&i)) {
            self.fit_all();
        }
    }
    fn fit_all(&mut self) {
        self.selected = None;
        self.fit = Some(join(self.data.base.die, self.data.candidate.die));
    }
    fn select(&mut self, i: usize, focus: bool) {
        self.selected = Some(i);
        if focus {
            self.fit = Some(footprint(&self.data.changes[i]));
            self.list_only = false;
        } else {
            self.group = Group::for_change(&self.data.changes[i]);
            if !self.index.contains(&i) {
                self.query.clear();
                self.swaps = false;
                self.filter();
            }
            self.scroll_to = self.index.iter().position(|n| *n == i);
        }
    }
    fn show(&mut self, ui: &mut Ui) {
        let d = &self.data;
        let [old, new] = colors(ui.visuals().dark_mode);
        ui.horizontal_wrapped(|ui| {
            ui.strong(&d.top);
            ui.weak(format!(
                "{}  →  {}",
                &d.base.head[..8],
                &d.candidate.head[..8]
            ))
            .on_hover_text(format!(
                "受检 GDS · SHA-256\n{}\n{}",
                d.base.checked_sha256, d.candidate.checked_sha256
            ));
            ui.separator();
            ui.label(format!(
                "网络 {}    有源实例 {}    辅助位置 {}",
                d.changed_nets,
                d.changed_active,
                d.changes.len() - d.changed_nets - d.changed_active
            ));
            ui.colored_label(old, format!("− {} 移除", d.removed));
            ui.colored_label(new, format!("+ {} 新增", d.added));
        });
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("边界面积 {:+.3}%", d.die_growth_pct()));
            if let Some(r) = d.active_growth_pct() {
                ui.weak(format!("有源单元面积 {r:+.3}%"));
            }
            ui.weak(format!("有源单元换型 {}", d.active_swaps));
        });
        ui.separator();
        let narrow = ui.available_width() < 510.;
        ui.horizontal_wrapped(|ui| {
            for (mode, name) in [
                (Mode::Overlay, "叠加"),
                (Mode::Base, "仅原版"),
                (Mode::New, "仅副本"),
            ] {
                if theme::tab(ui, self.mode == mode, name).clicked() {
                    self.mode = mode;
                }
            }
            ui.separator();
            if ui
                .button("全图")
                .on_hover_text("恢复全图并取消高亮")
                .clicked()
            {
                self.fit_all();
            }
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("定位"))
                .clicked()
                && let Some(i) = self.selected
            {
                self.select(i, true);
            }
            if narrow {
                if ui
                    .button(if self.list_only {
                        "画布"
                    } else {
                        "对象列表"
                    })
                    .clicked()
                {
                    self.list_only = !self.list_only;
                }
            } else {
                ui.weak("滚轮缩放 · 拖动平移 · 单击选中");
            }
        });
        let w = ui.available_width();
        let has_placement = self
            .selected
            .is_some_and(|i| self.data.changes[i].placement.is_some());
        let h = (ui.available_height() - if has_placement || narrow { 84. } else { 55. }).max(145.);
        ui.horizontal_top(|ui| {
            let side = (w * 0.31).clamp(218., 282.);
            if narrow && self.list_only {
                self.sidebar(ui, h);
                return;
            }
            let graph = if narrow {
                w
            } else {
                (w - side - ui.spacing().item_spacing.x).max(200.)
            };
            self.canvas(ui, vec2(graph, h));
            if !narrow {
                ui.allocate_ui_with_layout(
                    vec2(side, h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        self.sidebar(ui, h);
                    },
                );
            }
        });
        if let Some(i) = self.selected {
            let d = &self.data.changes[i];
            ui.horizontal_wrapped(|ui| {
                ui.strong(&d.id);
                ui.colored_label(old, format!("−{}", d.removed.len()));
                ui.colored_label(new, format!("+{}", d.added.len()));
                if let Some(p) = &d.placement {
                    ui.label(p);
                } else {
                    ui.label(format!(
                        "主干变化 {:+.3} µm",
                        d.trunk_delta_dbu as f64 / f64::from(self.data.dbu_per_micron)
                    ));
                }
            });
        } else {
            ui.weak("选择列表中的对象可放大差异，共同图形显示为灰色。");
        }
        ui.weak(match self.group {
            Group::Site => "按坐标比较填充、衬底接触及边界单元，忽略自动编号变化。",
            _ => "对比顶层布线、过孔和实例位置。排除密度填充层、标签及单元内部图形。",
        });
    }
    fn sidebar(&mut self, ui: &mut Ui, h: f32) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            for (flag, label) in [
                (Group::Net, "网络"),
                (Group::Cell, "实例"),
                (Group::Site, "辅助"),
            ] {
                if theme::tab(ui, self.group == flag, label).clicked() {
                    self.group = flag;
                    self.swaps = false;
                    self.query.clear();
                    self.fit_all();
                    changed = true;
                }
            }
            theme::count_badge(ui, self.index.len());
        });
        let swaps = self.group == Group::Cell && self.data.active_swaps > 0;
        if swaps && ui.checkbox(&mut self.swaps, "仅看有源单元换型").changed() {
            changed = true;
            self.fit_all();
        }
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("搜索名称…")
                .desired_width(ui.available_width() - 10.),
        );
        if response.changed() || changed {
            self.filter();
        }
        if self.index.is_empty() {
            ui.weak(if self.query.is_empty() {
                "本类对象没有变更"
            } else {
                "没有匹配的对象"
            });
            return;
        }
        ui.weak(match self.group {
            Group::Cell => "有源实例名称",
            Group::Site => "辅助单元位置 (DBU)",
            Group::Net => "网络名称    /    主干变化 (µm)",
        });
        let mut picked = None;
        let row = 24.;
        let height = (h - if swaps { 129. } else { 100. }).max(40.);
        let spacing = ui.spacing().item_spacing.y;
        let mut list = egui::ScrollArea::vertical()
            .id_salt("diff-objects")
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(n) = self.scroll_to.take() {
            list = list.vertical_scroll_offset((n as f32 * (row + spacing) - height * 0.4).max(0.));
        }
        list.show_rows(ui, row, self.index.len(), |ui, range| {
            for n in range {
                let i = self.index[n];
                let d = &self.data.changes[i];
                let name = d.id.split_once(':').map_or(d.id.as_str(), |p| p.1);
                let w = ui.available_width();
                let (rect, r) = ui.allocate_exact_size(vec2(w, row), egui::Sense::click());
                let selected = self.selected == Some(i);
                let p = theme::palette(ui);
                if selected || r.hovered() {
                    ui.painter().rect_filled(
                        rect,
                        4.,
                        if selected {
                            theme::active_fill(ui)
                        } else {
                            p.hover
                        },
                    );
                }
                let delta = d.trunk_delta_dbu;
                let name_width = if d.active_swap {
                    w - 42.
                } else if delta == 0 {
                    w
                } else {
                    w - 68.
                };
                let short = if name.chars().count() as f32 * 7. > name_width {
                    format!(
                        "{}…",
                        name.chars()
                            .take((name_width / 7.).max(2.) as usize - 1)
                            .collect::<String>()
                    )
                } else {
                    name.to_owned()
                };
                ui.painter()
                    .with_clip_rect(rect.intersect(ui.clip_rect()))
                    .text(
                        rect.left_center() + vec2(4., 0.),
                        egui::Align2::LEFT_CENTER,
                        short,
                        egui::FontId::monospace(11.8),
                        if selected {
                            theme::active_ink(ui)
                        } else {
                            p.text
                        },
                    );
                if d.active_swap {
                    ui.painter().text(
                        rect.right_center() - vec2(4., 0.),
                        egui::Align2::RIGHT_CENTER,
                        "换型",
                        egui::FontId::proportional(11.8),
                        theme::active_ink(ui),
                    );
                } else if delta != 0 {
                    ui.painter().text(
                        rect.right_center() - vec2(3., 0.),
                        egui::Align2::RIGHT_CENTER,
                        format!("{:+.2}", delta as f64 / f64::from(self.data.dbu_per_micron)),
                        egui::FontId::monospace(11.8),
                        p.muted,
                    );
                }
                if r.clicked() {
                    picked = Some(i);
                }
                r.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{}\n移除 {}    新增 {}",
                        d.id,
                        d.removed.len(),
                        d.added.len()
                    ));
            }
        });
        if let Some(i) = picked {
            self.select(i, true);
        }
    }
}
