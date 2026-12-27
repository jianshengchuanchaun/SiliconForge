//! Compact editor chrome. The left dock reserves no width when hidden.
//! The right side stays free for DRC locations even when an object is selected.
use super::*;
use egui::{Align, Button, Frame, Layout, Margin, RichText, ScrollArea, Ui, vec2};
#[cfg(test)]
mod tests;
mod toolbar;

#[derive(Clone)]
struct Dock {
    navigator: bool,
    details: bool,
    document: String,
    layer_filter: String,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            navigator: true,
            details: true,
            document: String::new(),
            layer_filter: String::new(),
        }
    }
}

fn rail(ui: &Ui) -> Frame {
    Frame::NONE
        .fill(theme::tool_surface(ui))
        .inner_margin(Margin::symmetric(10, 6))
}

fn compact(ui: &mut Ui) {
    ui.visuals_mut().selection.bg_fill = theme::active_fill(ui);
    ui.spacing_mut().interact_size.y = 22.;
    ui.spacing_mut().button_padding = vec2(6., 2.);
    ui.spacing_mut().item_spacing = vec2(4., 2.);
}

/// Truncated labels and a stable row height keep virtualized scrolling accurate.
pub(super) fn list_row(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let palette = theme::palette(ui);
    let color = if selected {
        palette.accent
    } else {
        palette.text
    };
    let width = ui.available_width();
    // Layer rows share the horizontal strip with a checkbox and a swatch.
    // Keep their aliases aligned with each other just like hierarchy names.
    let layout = ui.layout().with_main_align(if ui.layout().is_horizontal() {
        Align::Min
    } else {
        Align::Center
    });
    ui.scope_builder(egui::UiBuilder::new().layout(layout), |ui| {
        ui.spacing_mut().button_padding.x = 9.;
        let inactive = &mut ui.visuals_mut().widgets.inactive;
        inactive.weak_bg_fill = Color32::TRANSPARENT;
        inactive.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().selection.stroke = egui::Stroke::NONE;
        let label = RichText::new(text).monospace().color(color).size(13.);
        let response = ui.add(
            Button::new(label)
                .min_size(vec2(width, 22.))
                .selected(selected)
                .corner_radius(5)
                .truncate(),
        );
        if selected {
            let line = response.rect.shrink2(vec2(3., 4.));
            ui.painter().rect_filled(
                egui::Rect::from_min_size(line.min, vec2(2., line.height())),
                1,
                theme::active_ink(ui),
            );
            if response.has_focus() {
                ui.painter().rect_stroke(
                    response.rect,
                    5,
                    egui::Stroke::new(1.0_f32, palette.accent),
                    egui::StrokeKind::Inside,
                );
            }
        }
        response.on_hover_text(text)
    })
    .inner
}

fn row(ui: &mut Ui, name: &str, value: impl ToString) {
    let palette = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(20.);
        ui.colored_label(palette.muted, name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let value = value.to_string();
            ui.add(egui::Label::new(RichText::new(&value).monospace().size(13.)).truncate())
                .on_hover_text(&value);
        });
    });
}

impl App {
    pub fn panels(&mut self, ctx: &Context) {
        let state = egui::Id::new("sf.layout.dock");
        let mut dock = ctx
            .data_mut(|d| d.get_temp::<Dock>(state))
            .unwrap_or_default();
        if dock.document != self.name {
            dock.document.clone_from(&self.name);
            dock.layer_filter.clear();
        }
        let dark = ctx.style().visuals.dark_mode;
        let surface = if dark {
            ctx.style().visuals.panel_fill
        } else {
            theme::SHELL_TOP
        };
        let bar = Frame::NONE
            .fill(surface)
            .inner_margin(Margin::symmetric(10, 0));
        egui::TopBottomPanel::top("toolbar")
            .exact_height(65.)
            .frame(bar)
            .show(ctx, |ui| {
                compact(ui);
                ui.spacing_mut().item_spacing.y = 0.;
                self.file_bar(ui);
                let rect = ui.available_rect_before_wrap();
                if !dark {
                    ui.painter()
                        .rect_filled(rect.expand2(vec2(10., 0.)), 0, theme::palette(ui).bg);
                }
                ui.painter().hline(
                    rect.expand2(vec2(10., 0.)).x_range(),
                    rect.top(),
                    egui::Stroke::new(1.0_f32, theme::palette(ui).border),
                );
                ui.add_space(1.);
                self.tool_bar(ui, &mut dock);
            });
        egui::TopBottomPanel::bottom("status")
            .exact_height(24.)
            .frame(bar)
            .show(ctx, |ui| {
                compact(ui);
                self.status_bar(ui);
            });

        if dock.navigator || dock.details {
            let max = (ctx.available_rect().width() * 0.34).clamp(210., 396.);
            egui::SidePanel::left("sidebar")
                .default_width(244.)
                .width_range(204.0..=max)
                .frame(Frame::NONE.fill(surface))
                .show(ctx, |ui| {
                    compact(ui);
                    let h = ui.available_height();
                    if dock.navigator {
                        egui::TopBottomPanel::top("layout.cells")
                            .resizable(true)
                            .default_height(h * 0.34)
                            .height_range(
                                120.0..=(h * if dock.details { 0.43 } else { 0.72 }).max(120.),
                            )
                            .frame(rail(ui))
                            .show_inside(ui, |ui| {
                                if let Some(id) =
                                    self.browser.show(ui, self.editor.document(), &self.cell)
                                {
                                    self.focus(id);
                                }
                            });
                    }
                    if dock.details {
                        let detail_frame = rail(ui).fill(theme::palette(ui).bg);
                        let props = |ui: &mut Ui| {
                            let salt = format!("{}:{:?}", self.cell.0, self.selected);
                            ScrollArea::vertical()
                                .id_salt(("properties", salt))
                                .min_scrolled_height(0.)
                                .auto_shrink([false, false])
                                .show(ui, |ui| self.inspector(ui));
                        };
                        if dock.navigator {
                            let max_h = (ui.available_height() - 132.).max(84.);
                            egui::TopBottomPanel::bottom("layout.details")
                                .resizable(true)
                                .default_height(168.)
                                .height_range(84.0..=max_h)
                                .frame(detail_frame)
                                .show_inside(ui, props);
                        } else {
                            detail_frame.show(ui, props);
                        }
                    }
                    if dock.navigator {
                        rail(ui).show(ui, |ui| self.layer_list(ui, &mut dock.layer_filter));
                    }
                });
        }
        if self.layer_popup {
            let mut open = true;
            egui::Window::new("新增绘制层")
                .open(&mut open)
                .resizable(false)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("图层");
                        ui.add(egui::DragValue::new(&mut self.candidate.0));
                        ui.label("数据类型");
                        ui.add(egui::DragValue::new(&mut self.candidate.1));
                    });
                    ui.add_space(4.);
                    if ui.add(theme::primary(ui, "使用图层并绘制矩形")).clicked() {
                        let color = style(self.layers.len());
                        self.layer = self.candidate;
                        self.layers.entry(self.layer).or_insert(color).visible = true;
                        dock.layer_filter.clear();
                        self.layer_popup = false;
                        self.set_tool(Tool::Box);
                    }
                });
            self.layer_popup &= open;
        }
        ctx.data_mut(|d| d.insert_temp(state, dock));
    }

    fn layer_list(&mut self, ui: &mut Ui, filter: &mut String) {
        let colors = theme::palette(ui);
        ui.horizontal(|ui| {
            theme::section(ui, "图层");
            if ui.available_width() > 164. || self.layers.len() < 1000 {
                theme::count_badge(ui, self.layers.len()).on_hover_text("全部图层数量，含隐藏图层");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("＋").on_hover_text("新增绘制层").clicked() {
                    self.candidate = (
                        self.layers
                            .keys()
                            .map(|k| k.0)
                            .max()
                            .unwrap_or(0)
                            .saturating_add(1),
                        0,
                    );
                    self.layer_popup = true;
                }
                if ui.button("全显").on_hover_text("显示全部图层").clicked() {
                    for s in self.layers.values_mut() {
                        s.visible = true;
                    }
                }
                if ui
                    .button("独显")
                    .on_hover_text("只显示当前绘制层")
                    .clicked()
                {
                    for (k, s) in &mut self.layers {
                        s.visible = *k == self.layer;
                    }
                }
            });
        });
        let matched = self.pdk.matches_layout(self.source_sha256.as_deref());
        let query = ui.add(
            egui::TextEdit::singleline(filter)
                .hint_text(if matched {
                    "按层名或层号筛选"
                } else {
                    "按层号筛选，如 16/0"
                })
                .desired_width(f32::INFINITY),
        );
        let needle = filter.trim().to_lowercase();
        let label = |key: Layer| {
            if matched && let Some(alias) = self.pdk.layer_label(key) {
                format!("{alias}  {}/{}", key.0, key.1)
            } else {
                format!("{}/{}", key.0, key.1)
            }
        };
        // Only compute off-screen labels for an explicit filter.
        let results = (!needle.is_empty()).then(|| {
            self.layers
                .keys()
                .copied()
                .filter(|k| label(*k).to_lowercase().contains(&needle))
                .collect::<Vec<_>>()
        });
        let n = results.as_ref().map_or(self.layers.len(), Vec::len);
        if n == 0 {
            ui.colored_label(colors.muted, "没有匹配的图层");
            return;
        }
        let mut scroll = ScrollArea::vertical()
            .id_salt("layers")
            .min_scrolled_height(0.)
            .auto_shrink([false, false]);
        if query.changed() {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, 22., n, |ui, range| {
            let keys: Vec<_> = if let Some(keys) = &results {
                keys[range].to_vec()
            } else {
                self.layers
                    .keys()
                    .skip(range.start)
                    .take(range.len())
                    .copied()
                    .collect()
            };
            for key in keys {
                let s = self.layers.get_mut(&key).expect("known layer");
                ui.push_id(key, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.visible, "")
                            .on_hover_text("切换图层可见性");
                        let mut swatch = theme::layer(s.color, ui.visuals().dark_mode);
                        ui.spacing_mut().interact_size.x = 30.;
                        if ui
                            .color_edit_button_srgba(&mut swatch)
                            .on_hover_text("更改显示颜色")
                            .changed()
                        {
                            s.color = swatch;
                        }
                        if list_row(ui, &label(key), key == self.layer).clicked() {
                            self.layer = key;
                            s.visible = true;
                        }
                    });
                });
            }
        });
    }

    fn inspector(&mut self, ui: &mut Ui) {
        let palette = theme::palette(ui);
        let doc = self.editor.document();
        let c = &doc.layout().cells[&self.cell];
        if let Some(key) = self.selected {
            let mut child = None;
            ui.horizontal(|ui| {
                theme::section(ui, "选中对象");
                let (name, i) = match key {
                    Element::Rectangle(i) => ("矩形", i),
                    Element::Polygon(i) => ("多边形", i),
                    Element::Path(i) => ("路径", i),
                    Element::Text(i) => ("文本", i),
                    Element::Instance(i) => ("实例", i),
                };
                ui.colored_label(palette.accent, format!("{name}  #{i}"));
            });
            match key {
                Element::Rectangle(i) => {
                    let s = &c.shapes[i];
                    let r = s.rect;
                    row(ui, "图层", format!("{}/{}", s.layer, s.datatype));
                    row(ui, "宽度", format!("{} DBU", r.max.x - r.min.x));
                    row(ui, "高度", format!("{} DBU", r.max.y - r.min.y));
                    row(ui, "左下角", format!("{}, {} DBU", r.min.x, r.min.y));
                }
                Element::Polygon(i) => {
                    let poly = &c.polygons[i];
                    row(ui, "图层", format!("{}/{}", poly.layer, poly.datatype));
                    row(ui, "顶点", poly.vertices.len());
                }
                Element::Path(i) => {
                    let path = &c.paths[i];
                    row(ui, "图层", format!("{}/{}", path.layer, path.datatype));
                    row(ui, "宽度", format!("{} DBU", path.width.unwrap_or(0)));
                    row(ui, "节点", path.points.len());
                }
                Element::Text(i) => {
                    let text = &c.texts[i];
                    row(ui, "图层", format!("{}/{}", text.layer, text.text_type));
                    row(ui, "文本", &text.string);
                }
                Element::Instance(i) => {
                    let inst = &c.instances[i];
                    row(ui, "引用单元", &inst.target.0);
                    if let Some(a) = inst.array {
                        row(ui, "阵列", format!("{} × {}", a.columns, a.rows));
                    }
                    row(
                        ui,
                        "旋转",
                        format!("{:.2}°", inst.transform.unwrap_or_default().degrees()),
                    );
                    if inst.transform.unwrap_or_default().reflected {
                        row(ui, "镜像", "X");
                    }
                    if ui
                        .button("进入子单元")
                        .on_hover_text("Enter  ·  进入实例的源单元")
                        .clicked()
                    {
                        child = Some(inst.target.clone());
                    }
                }
            }
            for (attr, value) in doc.properties(&self.cell, key) {
                row(ui, &format!("属性 {attr}"), value);
            }
            if let Some(id) = child {
                self.focus(id);
            }
        } else {
            theme::section(ui, "当前单元");
            ui.add(
                egui::Label::new(
                    RichText::new(&self.cell.0)
                        .monospace()
                        .color(palette.accent),
                )
                .truncate(),
            )
            .on_hover_text(&self.cell.0);
            let s = doc.summaries()[&self.cell];
            row(ui, "矩形", crate::studio::count(s.occurrences));
            row(ui, "多边形", crate::studio::count(s.polygon_occurrences));
            row(ui, "路径", crate::studio::count(s.path_occurrences));
            row(ui, "文本", crate::studio::count(s.text_occurrences));
            row(ui, "1 DBU", format!("{:.3} nm", self.um() * 1000.));
            if s.bbox_estimated {
                ui.colored_label(palette.muted, "边界为估算值");
            }
        }
    }
}
