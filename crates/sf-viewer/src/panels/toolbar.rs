//! The file strip and tool strip keep the same commands and native hotkeys.
use super::*;
use egui::{Button, Sense, Stroke, TextStyle, WidgetInfo, WidgetType};

fn tool_button(
    ui: &mut Ui,
    tool: Tool,
    name: &str,
    selected: bool,
    compact: bool,
) -> egui::Response {
    let colors = theme::palette(ui);
    let label = ui.painter().layout_no_wrap(
        name.to_owned(),
        TextStyle::Button.resolve(ui.style()),
        colors.text,
    );
    let w = if compact { 28. } else { 32. + label.size().x };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.), Sense::click());
    resp.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, name)
    });
    let vis = ui.style().interact_selectable(&resp, selected);
    let p = ui.painter();
    let icon = if selected {
        theme::active_ink(ui)
    } else {
        vis.text_color()
    };
    if selected || resp.hovered() || resp.has_focus() || resp.highlighted() {
        let fill = if selected {
            theme::active_fill(ui)
        } else {
            vis.weak_bg_fill
        };
        let edge = if resp.has_focus() {
            Stroke::new(1.0_f32, colors.accent)
        } else if selected {
            Stroke::NONE
        } else {
            vis.bg_stroke
        };
        p.rect(rect, 5., fill, edge, egui::StrokeKind::Inside);
        if selected {
            theme::active_line(ui, rect.shrink2(vec2(5., 0.)));
        }
    }
    let center = rect.left_center() + vec2(if compact { 14. } else { 13. }, 0.);
    let trace = |a: &[(i8, i8)]| {
        let points = a
            .iter()
            .map(|&(x, y)| center + vec2(f32::from(x), f32::from(y)))
            .collect();
        p.add(egui::Shape::line(points, Stroke::new(1.4_f32, icon)));
    };
    match tool {
        Tool::Select => trace(&[
            (-5, -7),
            (-4, 5),
            (-1, 2),
            (2, 7),
            (5, 5),
            (2, 0),
            (6, -1),
            (-5, -7),
        ]),
        Tool::Pan => trace(&[
            (-4, 3),
            (-7, -1),
            (-6, -3),
            (-3, -1),
            (-3, -6),
            (-1, -6),
            (-1, -2),
            (-1, -7),
            (1, -7),
            (1, -2),
            (1, -6),
            (3, -6),
            (3, -2),
            (3, -4),
            (5, -4),
            (5, 3),
            (3, 6),
            (-2, 6),
            (-4, 3),
        ]),
        Tool::Ruler => {
            trace(&[(-7, 3), (3, -7), (7, -3), (-3, 7), (-7, 3)]);
            for i in [-4, -1, 2] {
                trace(&[(i, -4 - i), (i + 2, -2 - i)]);
            }
        }
        Tool::Box => {
            trace(&[(-6, -5), (6, -5), (6, 5), (-6, 5), (-6, -5)]);
            for d in [vec2(-6., -5.), vec2(6., 5.)] {
                p.rect_filled(
                    egui::Rect::from_center_size(center + d, vec2(3., 3.)),
                    0.,
                    icon,
                );
            }
        }
        Tool::Move => {
            trace(&[(-7, 0), (7, 0)]);
            trace(&[(0, -7), (0, 7)]);
            for i in [-7_i8, 7] {
                let j = i - i.signum() * 3;
                trace(&[(j, -3), (i, 0), (j, 3)]);
                trace(&[(-3, j), (0, i), (3, j)]);
            }
        }
    }
    if !compact {
        p.galley_with_override_text_color(
            rect.left_center() + vec2(25., -label.size().y * 0.5),
            label,
            if selected {
                colors.accent
            } else {
                vis.text_color()
            },
        );
    }
    resp
}

impl App {
    pub(super) fn file_bar(&mut self, ui: &mut Ui) {
        let colors = theme::palette(ui);
        let wide = ui.available_width() >= 1050.;
        ui.horizontal(|ui| {
            ui.set_height(32.);
            // The first strip is a menu. Keep the backgrounds for focus,
            // hover and open tools, without boxing every command at rest.
            let idle = &mut ui.visuals_mut().widgets.inactive;
            idle.weak_bg_fill = Color32::TRANSPARENT;
            idle.bg_stroke = Stroke::NONE;
            let (logo, home) = ui.allocate_exact_size(vec2(28., 28.), Sense::click());
            home.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "返回工作台")
            });
            if home.has_focus() || home.hovered() {
                let style = ui.style().interact(&home);
                ui.painter().rect(
                    logo,
                    5,
                    style.weak_bg_fill,
                    style.bg_stroke,
                    egui::StrokeKind::Inside,
                );
            }
            crate::studio::mark(
                ui.painter(),
                logo.center(),
                colors.accent,
                if ui.visuals().dark_mode {
                    colors.accent
                } else {
                    theme::SHELL_PINK
                },
            );
            if home
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("返回工作台")
                .clicked()
            {
                self.go_home = true;
            }
            if ui
                .button(RichText::new("← 工作台").color(colors.accent))
                .on_hover_text("保留当前版图并返回 SiliconForge Studio")
                .clicked()
            {
                self.go_home = true;
            }
            ui.separator();
            if ui.button("新建").on_hover_text("新建空白 GDS").clicked() && self.can_discard()
            {
                self.replace_doc(Self::from_doc(
                    Editor::blank().into_document(),
                    "untitled.gds".into(),
                ));
            }
            if ui
                .button("打开…")
                .on_hover_text("Ctrl+O  ·  也可拖入 GDSII 文件")
                .clicked()
            {
                self.open();
            }
            if ui
                .button("保存副本…")
                .on_hover_text("Ctrl+S  ·  仅写入新文件")
                .clicked()
            {
                self.save();
            }
            if ui
                .button("示例")
                .on_hover_text("加载内置阵列版图")
                .clicked()
                && self.can_discard()
            {
                self.replace_doc(Self::demo());
            }
            ui.separator();
            if ui
                .add_enabled(self.editor.can_undo(), Button::new("撤销"))
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(self.editor.can_redo(), Button::new("重做"))
                .on_hover_text("Ctrl+Y  ·  Ctrl+Shift+Z")
                .clicked()
            {
                self.redo();
            }
            ui.separator();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button(if ui.visuals().dark_mode {
                        "浅色模式"
                    } else {
                        "深色模式"
                    })
                    .on_hover_text("切换 Studio 主题并记住选择")
                    .clicked()
                {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(egui::Id::new("sf.theme.toggle"), true));
                }
                ui.separator();
                let active = ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(egui::Id::new("sf.chat.open")))
                    .unwrap_or(false);
                if crate::studio::chat_button(ui, active, wide) {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(egui::Id::new("sf.chat.toggle"), true));
                }
                ui.toggle_value(&mut self.review.open, "人工复核")
                    .on_hover_text("核对 DRC 和 LVS 报告，记录复核决定");
                let busy = self.pdk.busy();
                ui.toggle_value(&mut self.pdk.open, "PDK")
                    .on_hover_text("加载工艺库，运行 Calibre DRC / LVS");
                if busy {
                    ui.spinner().on_hover_text("工艺检查正在运行");
                }
                ui.toggle_value(&mut self.digital.open, "后端")
                    .on_hover_text("设计数据库、RTL 综合和布局布线");
                ui.toggle_value(&mut self.assistant.open, "AI 讨论")
                    .on_hover_text("模型路由与多模型讨论");
                ui.separator();
                let name = format!("{}{}", if self.dirty { "* " } else { "" }, self.name);
                let size = ui.available_size();
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    if wide {
                        ui.colored_label(colors.muted, "版图编辑器");
                    }
                    ui.add(egui::Label::new(RichText::new(&name).strong()).truncate())
                        .on_hover_text(&name);
                });
            });
        });
    }

    pub(super) fn tool_bar(&mut self, ui: &mut Ui, dock: &mut Dock) {
        let colors = theme::palette(ui);
        let compact = ui.available_width() < 880.;
        ui.horizontal(|ui| {
            ui.set_height(32.);
            for (tool, name, help) in [
                (Tool::Select, "选择", "V  ·  点选图形，双击实例进入子单元"),
                (
                    Tool::Pan,
                    "平移",
                    "H  ·  按住鼠标拖动，或随时使用中键、右键平移",
                ),
                (Tool::Ruler, "测量", "R  ·  依次点选两点测量距离"),
                (Tool::Box, "矩形", "B  ·  在绘制层点选两个对角"),
                (Tool::Move, "移动", "M  ·  点选锚点，再点选目标位置"),
            ] {
                if tool_button(ui, tool, name, self.tool == tool, compact)
                    .on_hover_text(format!("{name}  ·  {help}"))
                    .clicked()
                {
                    self.set_tool(tool);
                }
            }
            if ui
                .add_enabled(self.selected.is_some(), Button::new("删除"))
                .on_hover_text("Delete  ·  删除所选对象")
                .clicked()
            {
                self.delete();
            }
            ui.separator();
            if ui
                .button("适配")
                .on_hover_text("F  ·  显示完整当前单元")
                .clicked()
            {
                self.fit = true;
            }
            if ui
                .add_enabled(!self.history.is_empty(), Button::new("返回"))
                .on_hover_text("Backspace  ·  恢复之前的单元和视图")
                .clicked()
            {
                self.back();
            }
            ui.separator();
            ui.checkbox(&mut self.grid, "网格")
                .on_hover_text("G  ·  切换网格可见性");
            ui.label("捕捉");
            ui.add(
                egui::DragValue::new(&mut self.snap)
                    .range(1..=1_000_000)
                    .suffix(" DBU"),
            )
            .on_hover_text("拖动调整步长，或点击输入整数数据库单位");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.toggle_value(&mut dock.details, "属性")
                    .on_hover_text("显示或隐藏当前单元与选中对象的属性");
                ui.toggle_value(&mut dock.navigator, "层次与图层")
                    .on_hover_text("显示或隐藏层次和图层浏览器");
                if ui.available_width() > 144. {
                    ui.separator();
                    let key = self.layer;
                    ui.label(
                        RichText::new(format!("{}/{}", key.0, key.1))
                            .monospace()
                            .color(colors.accent),
                    );
                    if let Some(s) = self.layers.get(&key) {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(14., 12.), Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            2.,
                            theme::layer(s.color, ui.visuals().dark_mode),
                        );
                        response.on_hover_text(if s.visible {
                            "绘制层可见"
                        } else {
                            "绘制层隐藏，绘制矩形时自动显示"
                        });
                    }
                    ui.colored_label(colors.muted, "绘制层");
                }
            });
        });
    }

    pub(super) fn status_bar(&self, ui: &mut Ui) {
        let colors = theme::palette(ui);
        ui.horizontal(|ui| {
            ui.set_height(24.);
            ui.monospace(format!(
                "X {:>9.4}   Y {:>9.4} µm",
                self.position.x as f64 * self.um(),
                self.position.y as f64 * self.um()
            ));
            ui.separator();
            if self.limited {
                ui.colored_label(colors.warn, "图形显示已达上限，请放大");
            } else if let Some(status) = self.large.status() {
                let status = match status {
                    "Building spatial index…" => "正在建立空间索引…",
                    "Vector detail · indexed" => "矢量细节",
                    "LOD · refining…" => "正在细化视图…",
                    "LOD overview · zoom for geometry" => "分级概览 · 放大查看细节",
                    "Rendering overview…" => "正在渲染概览…",
                    s => s,
                };
                ui.colored_label(colors.accent, status);
            } else {
                let s = self.editor.document().summaries()[&self.cell];
                let total = s
                    .occurrences
                    .saturating_add(s.polygon_occurrences)
                    .saturating_add(s.path_occurrences)
                    .saturating_add(s.text_occurrences);
                ui.colored_label(
                    colors.muted,
                    format!("{} 个对象", crate::studio::count(total)),
                );
            }
            ui.separator();
            let help = if !self.notice.is_empty() {
                self.notice.as_str()
            } else {
                match self.tool {
                    Tool::Select => "滚轮缩放  ·  中键或右键平移  ·  F 适配",
                    Tool::Pan => "拖动画布平移  ·  Esc 返回选择",
                    Tool::Ruler => "点选两点测量  ·  Esc 清除",
                    Tool::Move => "点选锚点和目标位置  ·  Esc 取消",
                    Tool::Box => "点选两个对角绘制矩形  ·  Esc 取消",
                }
            };
            ui.add(egui::Label::new(RichText::new(help).color(colors.muted)).truncate())
                .on_hover_text(help);
        });
    }
}
