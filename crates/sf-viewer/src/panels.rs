use super::*;
use egui::{Align, Layout, RichText, Ui, vec2};

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.);
    ui.label(
        RichText::new(text)
            .size(11.)
            .strong()
            .color(crate::theme::color(ui, MUTED)),
    );
}

fn row(ui: &mut Ui, name: &str, value: impl ToString) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).color(crate::theme::color(ui, MUTED)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.monospace(value.to_string());
        });
    });
}

fn brand(ui: &mut Ui) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(27., 27.), egui::Sense::hover());
    for i in (0..3).rev() {
        let center = r.center() + vec2(0., (i as f32 - 1.) * 5.);
        let c = if i == 0 {
            crate::theme::color(ui, ACCENT)
        } else {
            Color32::from_rgb(46, 131, 134)
        };
        ui.painter().add(egui::Shape::convex_polygon(
            [vec2(0., -6.), vec2(13., 0.), vec2(0., 6.), vec2(-13., 0.)]
                .map(|d| center + d)
                .to_vec(),
            c,
            egui::Stroke::new(1.0_f32, BG),
        ));
    }
    ui.button(
        RichText::new("工作台")
            .strong()
            .size(15.)
            .color(crate::theme::color(ui, ACCENT)),
    )
    .on_hover_text("返回 SiliconForge Studio  ·  保留当前版图")
    .clicked()
}

impl App {
    pub fn panels(&mut self, ctx: &Context) {
        egui::TopBottomPanel::top("toolbar")
            .exact_height(104.)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(43.);
                    ui.add_space(4.);
                    if brand(ui) {
                        self.go_home = true;
                    }
                    ui.add_space(6.);
                    if ui.button("New").clicked() && self.can_discard() {
                        self.replace_doc(Self::from_doc(
                            Editor::blank().into_document(),
                            "untitled.gds".into(),
                        ));
                    }
                    if ui
                        .button("Open…")
                        .on_hover_text("Ctrl+O or drop a GDSII file")
                        .clicked()
                    {
                        self.open();
                    }
                    if ui
                        .button("Save copy…")
                        .on_hover_text("Ctrl+S · New file only")
                        .clicked()
                    {
                        self.save();
                    }
                    if ui.button("Demo").clicked() && self.can_discard() {
                        self.replace_doc(Self::demo());
                    }
                    ui.toggle_value(
                        &mut self.assistant.open,
                        RichText::new("AI")
                            .strong()
                            .color(crate::theme::color(ui, ACCENT)),
                    )
                    .on_hover_text("Model routing and discussion");
                    ui.toggle_value(&mut self.digital.open, "Backend")
                        .on_hover_text("Design database, RTL synthesis, placement and routing");
                    let busy = self.pdk.busy();
                    ui.toggle_value(&mut self.pdk.open, if busy { "PDK …" } else { "PDK" })
                        .on_hover_text("Load process kit · Calibre DRC / LVS");
                    ui.toggle_value(&mut self.review.open, "Review")
                        .on_hover_text(
                            "Inspect local DRC and LVS reports and record a human decision",
                        );
                    ui.separator();
                    if ui
                        .add_enabled(self.editor.can_undo(), egui::Button::new("Undo"))
                        .on_hover_text("Ctrl+Z")
                        .clicked()
                    {
                        self.undo();
                    }
                    if ui
                        .add_enabled(self.editor.can_redo(), egui::Button::new("Redo"))
                        .on_hover_text("Ctrl+Y")
                        .clicked()
                    {
                        self.redo();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(6.);
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .color(crate::theme::color(ui, MUTED)),
                        );
                        ui.separator();
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{}{}",
                                    if self.dirty { "* " } else { "" },
                                    self.name
                                ))
                                .color(crate::theme::color(ui, ACCENT)),
                            )
                            .truncate(),
                        );
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.set_height(35.);
                    for (tool, name, help) in [
                        (
                            Tool::Select,
                            "Select",
                            "V · Click geometry or double-click to enter a child cell",
                        ),
                        (Tool::Pan, "Pan", "H · Drag the canvas"),
                        (Tool::Ruler, "Ruler", "R · Two points to measure"),
                        (Tool::Box, "Box", "B · Two corners on active layer"),
                        (
                            Tool::Move,
                            "Move",
                            "M · Move selected object from anchor to destination",
                        ),
                    ] {
                        if ui
                            .selectable_label(self.tool == tool, name)
                            .on_hover_text(help)
                            .clicked()
                        {
                            self.set_tool(tool);
                        }
                    }
                    if ui
                        .add_enabled(self.selected.is_some(), egui::Button::new("Delete"))
                        .on_hover_text("Delete selected local object")
                        .clicked()
                    {
                        self.delete();
                    }
                    ui.separator();
                    if ui
                        .button("Fit")
                        .on_hover_text("F · Fit active cell")
                        .clicked()
                    {
                        self.fit = true;
                    }
                    if ui
                        .add_enabled(!self.history.is_empty(), egui::Button::new("Back"))
                        .on_hover_text("Backspace · previous cell and zoom")
                        .clicked()
                    {
                        self.back();
                    }
                    ui.checkbox(&mut self.grid, "Grid");
                    ui.label("Snap");
                    ui.add(
                        egui::DragValue::new(&mut self.snap)
                            .range(1..=1_000_000)
                            .suffix(" DBU"),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(6.);
                        ui.colored_label(
                            crate::theme::color(ui, ACCENT),
                            format!("{} / {}", self.layer.0, self.layer.1),
                        );
                        ui.colored_label(crate::theme::color(ui, MUTED), "Draw layer");
                    });
                });
                ui.add_space(3.);
            });

        egui::TopBottomPanel::bottom("status")
            .exact_height(33.)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(26.);
                    ui.monospace(format!(
                        "X {:>9.4}   Y {:>9.4} µm",
                        self.position.x as f64 * self.um(),
                        self.position.y as f64 * self.um()
                    ));
                    ui.separator();
                    if self.limited {
                        ui.colored_label(
                            crate::theme::color(ui, Color32::LIGHT_YELLOW),
                            "Preview limit reached · Zoom in",
                        );
                    } else if let Some(status) = self.large.status() {
                        ui.colored_label(crate::theme::color(ui, ACCENT), status);
                    } else {
                        let summary = self.editor.document().summaries()[&self.cell];
                        let total = summary
                            .occurrences
                            .saturating_add(summary.polygon_occurrences)
                            .saturating_add(summary.path_occurrences)
                            .saturating_add(summary.text_occurrences);
                        ui.colored_label(
                            crate::theme::color(ui, MUTED),
                            format!("{total} objects"),
                        );
                    }
                    ui.separator();
                    let help = if !self.notice.is_empty() {
                        self.notice.as_str()
                    } else {
                        match self.tool {
                            Tool::Select => {
                                "Wheel to zoom   ·   Middle/right drag to pan   ·   F to fit"
                            }
                            Tool::Pan => "Drag to pan   ·   Esc to select",
                            Tool::Ruler => "Pick two points   ·   Esc to clear",
                            Tool::Move => {
                                "Select an object, then pick a destination   ·   Esc to cancel"
                            }
                            Tool::Box => "Pick two corners   ·   Esc to cancel",
                        }
                    };
                    ui.add(egui::Label::new(help).truncate())
                        .on_hover_text(help);
                });
            });

        egui::SidePanel::left("sidebar")
            .default_width(232.)
            .width_range(190.0..=350.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("inspector")
                    .show(ui, |ui| {
                        ui.add_space(7.);
                        heading(ui, "CELL HIERARCHY");
                        if let Some(id) = self.browser.show(ui, self.editor.document(), &self.cell)
                        {
                            self.focus(id);
                        }
                        ui.add_space(4.);
                        ui.separator();
                        ui.horizontal(|ui| {
                            heading(ui, "LAYERS");
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .small_button("+")
                                    .on_hover_text("Add drawing layer")
                                    .clicked()
                                {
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
                                if ui.small_button("All").clicked() {
                                    for s in self.layers.values_mut() {
                                        s.visible = true;
                                    }
                                }
                                if ui.small_button("Solo").clicked() {
                                    for (k, s) in &mut self.layers {
                                        s.visible = *k == self.layer;
                                    }
                                }
                            });
                        });
                        let matched = self.pdk.matches_layout(self.source_sha256.as_deref());
                        egui::ScrollArea::vertical()
                            .id_salt("layers")
                            .max_height(246.)
                            .show_rows(ui, 26., self.layers.len(), |ui, range| {
                                for (key, s) in
                                    self.layers.iter_mut().skip(range.start).take(range.len())
                                {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut s.visible, "").on_hover_text("Show layer");
                                        let mut swatch =
                                            crate::theme::layer(s.color, ui.visuals().dark_mode);
                                        if ui.color_edit_button_srgba(&mut swatch).changed() {
                                            s.color = swatch;
                                        }
                                        let alias = if matched {
                                            self.pdk.layer_label(*key)
                                        } else {
                                            None
                                        };
                                        let label = if let Some(name) = alias {
                                            format!("{name}  {}/{}", key.0, key.1)
                                        } else {
                                            format!("{:>3} / {:<3}", key.0, key.1)
                                        };
                                        if ui
                                            .selectable_label(
                                                *key == self.layer,
                                                RichText::new(label).monospace(),
                                            )
                                            .clicked()
                                        {
                                            self.layer = *key;
                                            s.visible = true;
                                        }
                                        if *key == self.layer && !matched {
                                            ui.colored_label(
                                                crate::theme::color(ui, ACCENT),
                                                "Edit",
                                            );
                                        }
                                    });
                                }
                            });
                        ui.add_space(5.);
                        ui.separator();
                        self.inspector(ui);
                    });
            });
        if self.layer_popup {
            let mut open = true;
            egui::Window::new("Drawing layer")
                .open(&mut open)
                .resizable(false)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Layer");
                        ui.add(egui::DragValue::new(&mut self.candidate.0));
                        ui.label("Datatype");
                        ui.add(egui::DragValue::new(&mut self.candidate.1));
                    });
                    if ui.button("Use layer").clicked() {
                        let color = style(self.layers.len());
                        self.layer = self.candidate;
                        self.layers.entry(self.layer).or_insert(color).visible = true;
                        self.layer_popup = false;
                        self.set_tool(Tool::Box);
                    }
                });
            self.layer_popup &= open;
        }
    }

    fn inspector(&mut self, ui: &mut Ui) {
        let doc = self.editor.document();
        let c = &doc.layout().cells[&self.cell];
        if let Some(key) = self.selected {
            heading(ui, "SELECTION");
            ui.colored_label(crate::theme::color(ui, ACCENT), format!("{key:?}"));
            let mut child = None;
            match key {
                Element::Rectangle(i) => {
                    let s = &c.shapes[i];
                    let r = s.rect;
                    row(ui, "Layer", format!("{}/{}", s.layer, s.datatype));
                    row(ui, "Width", format!("{} DBU", r.max.x - r.min.x));
                    row(ui, "Height", format!("{} DBU", r.max.y - r.min.y));
                }
                Element::Polygon(i) => row(ui, "Vertices", c.polygons[i].vertices.len()),
                Element::Path(i) => row(
                    ui,
                    "Width",
                    format!("{} DBU", c.paths[i].width.unwrap_or(0)),
                ),
                Element::Text(i) => {
                    ui.label(&c.texts[i].string);
                }
                Element::Instance(i) => {
                    let inst = &c.instances[i];
                    row(ui, "Master", &inst.target.0);
                    if let Some(a) = inst.array {
                        row(ui, "Array", format!("{} × {}", a.columns, a.rows));
                    }
                    row(
                        ui,
                        "Angle",
                        format!("{:.2}°", inst.transform.unwrap_or_default().degrees()),
                    );
                    if inst.transform.unwrap_or_default().reflected {
                        row(ui, "Mirror", "X");
                    }
                    if ui.button("Enter cell").clicked() {
                        child = Some(inst.target.clone());
                    }
                }
            }
            for (attr, value) in doc.properties(&self.cell, key) {
                row(ui, &format!("Attr {attr}"), value);
            }
            if let Some(id) = child {
                self.focus(id);
            }
        } else {
            heading(ui, "ACTIVE CELL");
            ui.colored_label(crate::theme::color(ui, ACCENT), &self.cell.0);
            let s = doc.summaries()[&self.cell];
            row(ui, "Rectangles", s.occurrences);
            row(ui, "Polygons", s.polygon_occurrences);
            row(ui, "Paths", s.path_occurrences);
            row(ui, "Labels", s.text_occurrences);
            row(ui, "DBU", format!("{:.3} nm", self.um() * 1000.));
            if s.bbox_estimated {
                ui.colored_label(crate::theme::color(ui, MUTED), "Estimated bounds");
            }
        }
    }
}
