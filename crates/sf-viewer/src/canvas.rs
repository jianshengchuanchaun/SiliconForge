use super::*;
use crate::scene::{Scene, xy};
use egui::{FontId, PointerButton, Rect, Stroke, pos2, vec2};

fn snap(p: [f64; 2], step: i64) -> Point {
    let q = |v: f64| ((v / step as f64).round() * step as f64) as i64;
    Point {
        x: q(p[0]),
        y: q(p[1]),
    }
}

impl App {
    fn click(&mut self, hit: Option<Element>, p: Point, double: bool) {
        match self.tool {
            Tool::Pan => {}
            Tool::Select => {
                self.selected = hit;
                if double && let Some(id) = self.child() {
                    self.focus(id);
                }
            }
            Tool::Ruler => {
                if let Some(first) = self.start.take() {
                    self.ruler = Some((first, p));
                } else {
                    self.ruler = None;
                    self.start = Some(p);
                }
            }
            Tool::Box => {
                if let Some(a) = self.start.take() {
                    let rect = sf_core::Rect {
                        min: Point {
                            x: a.x.min(p.x),
                            y: a.y.min(p.y),
                        },
                        max: Point {
                            x: a.x.max(p.x),
                            y: a.y.max(p.y),
                        },
                    };
                    self.layers.get_mut(&self.layer).unwrap().visible = true;
                    self.apply(Edit::Box {
                        layer: self.layer.0,
                        datatype: self.layer.1,
                        rect,
                    });
                } else {
                    self.start = Some(p);
                }
            }
            Tool::Move => {
                if let (Some(element), Some(anchor)) = (self.selected, self.start.take()) {
                    let delta = Point {
                        x: p.x.saturating_sub(anchor.x),
                        y: p.y.saturating_sub(anchor.y),
                    };
                    self.apply(Edit::Move { element, delta });
                    self.set_tool(Tool::Select);
                } else {
                    self.selected = self.selected.or(hit);
                    if self.selected.is_some() {
                        self.start = Some(p);
                    }
                }
            }
        }
    }

    fn paint_grid(&self, ui: &egui::Ui, painter: &egui::Painter, r: Rect) -> (f32, f64) {
        let dot = crate::theme::color(ui, Color32::from_rgb(51, 66, 86));
        let step = 10_f64.powf((80. / self.camera.zoom).log10().floor());
        let units = if step * self.camera.zoom < 16. {
            step * 5.
        } else {
            step
        };
        let spacing = (units * self.camera.zoom) as f32;
        let origin = self.camera.screen(r, [0., 0.]);
        if self.grid {
            let mut x = r.left() + (origin.x - r.left()).rem_euclid(spacing);
            while x < r.right() {
                let mut y = r.top() + (origin.y - r.top()).rem_euclid(spacing);
                while y < r.bottom() {
                    painter.circle_filled(pos2(x, y), 0.85, dot);
                    y += spacing;
                }
                x += spacing;
            }
            let line = Stroke::new(
                1.0_f32,
                crate::theme::color(ui, Color32::from_rgb(50, 79, 93)),
            );
            if r.x_range().contains(origin.x) {
                painter.vline(origin.x, r.y_range(), line);
            }
            if r.y_range().contains(origin.y) {
                painter.hline(r.x_range(), origin.y, line);
            }
        }
        let n = (100. / spacing).floor().max(1.);
        (n * spacing, f64::from(n) * units * self.um())
    }

    // A dense layout can cover either corner. Composite the annotations above
    // the geometry but below measurements and verification markers.
    fn annotations(&self, ui: &egui::Ui, painter: &egui::Painter, r: Rect, scale: (f32, f64)) {
        let p = crate::theme::palette(ui);
        let font = FontId::monospace(12.);
        let mut title = egui::text::LayoutJob::simple_singleline(
            format!("{}   /   {}", self.editor.document().name(), self.cell.0),
            font.clone(),
            p.text,
        );
        title.wrap.max_width = (r.width() - 32.).max(1.);
        title.wrap.max_rows = 1;
        title.wrap.break_anywhere = true;
        let g = painter.layout_job(title);
        let pos = r.left_top() + vec2(16., 14.);
        painter.rect_filled(
            Rect::from_min_size(pos, g.size()).expand2(vec2(6., 3.)),
            4,
            p.bg,
        );
        painter.galley(pos, g, p.text);

        let (span, length) = scale;
        let label = if length < 0.1 {
            format!("{:.2} nm", length * 1000.)
        } else {
            format!("{length:.2} µm")
        };
        let g = painter.layout_no_wrap(label, font, p.text);
        let width = span.max(g.size().x);
        let pos = r.right_bottom() - vec2(22. + width / 2., 22.);
        let start = pos - vec2(g.size().x / 2., 6. + g.size().y);
        painter.rect_filled(
            Rect::from_min_max(
                pos2(pos.x - width / 2. - 6., start.y - 3.),
                pos + vec2(width / 2. + 6., 8.),
            ),
            4,
            p.bg,
        );
        painter.galley(start, g, p.text);
        let line = Stroke::new(1.5_f32, p.text);
        let ends = [pos.x - span / 2., pos.x + span / 2.];
        painter.hline(ends[0]..=ends[1], pos.y, line);
        for x in ends {
            painter.vline(x, (pos.y - 4.)..=pos.y + 4., line);
        }
    }

    pub fn canvas(&mut self, ctx: &Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(if ctx.style().visuals.dark_mode {
                CANVAS
            } else {
                Color32::from_rgb(249, 251, 253)
            }))
            .show(ctx, |ui| {
                let (r, response) =
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                if !r.is_positive() {
                    return;
                }
                let painter = ui.painter_at(r);
                if let Some(camera) = self.review.locator.focus(r, self.um()) {
                    self.camera = camera;
                    self.fit = false;
                    self.set_tool(Tool::Select);
                    self.selected = None;
                    self.ruler = None;
                }
                if self.fit {
                    self.probe = None;
                    // Initial window DPI and side panels can settle over several
                    // frames. Follow the available rectangle until the user moves.
                    self.camera.fit(
                        self.editor.document().summaries()[&self.cell].bbox,
                        r.size(),
                    );
                }
                if let Some(probe) = &mut self.probe {
                    probe.focus(r, &mut self.camera);
                }
                let cursor = response.hover_pos();
                if let Some(pt) = cursor {
                    let delta = ctx.input(|i| i.smooth_scroll_delta.y);
                    if delta != 0. {
                        self.fit = false;
                        self.camera.zoom_at(r, pt, (delta as f64 * 0.004).exp());
                    }
                    self.position = snap(self.camera.world(r, pt), self.snap);
                    ctx.set_cursor_icon(match self.tool {
                        Tool::Pan => egui::CursorIcon::Grab,
                        Tool::Select => egui::CursorIcon::Default,
                        _ => egui::CursorIcon::Crosshair,
                    });
                }
                if response.dragged_by(PointerButton::Middle)
                    || response.dragged_by(PointerButton::Secondary)
                    || (self.tool == Tool::Pan && response.dragged_by(PointerButton::Primary))
                {
                    self.fit = false;
                    self.camera.pan(response.drag_delta());
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                let scale = self.paint_grid(ui, &painter, r);
                let accent = crate::theme::color(ui, ACCENT);
                let light_layers;
                let styles = if ui.visuals().dark_mode {
                    &self.layers
                } else {
                    light_layers = self
                        .layers
                        .iter()
                        .map(|(k, style)| {
                            let mut copy = *style;
                            copy.color = crate::theme::layer(copy.color, false);
                            (*k, copy)
                        })
                        .collect();
                    &light_layers
                };
                let mut scene = Scene {
                    doc: self.editor.document(),
                    styles,
                    camera: self.camera,
                    painter: painter.clone(),
                    viewport: r,
                    selected: self.selected,
                    cursor,
                    hit: None,
                    count: 0,
                    remaining: 120_000,
                    limited: false,
                };
                if !self.large.draw(&mut scene, &self.cell, response.clicked()) {
                    scene.draw(&self.cell);
                }
                self.annotations(ui, &painter, r, scale);
                self.count = scene.count;
                self.limited = scene.limited;
                let hit = scene.hit;
                if response.clicked() && cursor.is_some() {
                    self.probe = None;
                    self.click(hit, self.position, response.double_clicked());
                }
                let stroke = Stroke::new(1.6_f32, accent);
                if let Some(start) = self.start
                    && cursor.is_some()
                {
                    let a = self.camera.screen(r, xy(start));
                    let b = self.camera.screen(r, xy(self.position));
                    if self.tool == Tool::Box {
                        let rect = Rect::from_two_pos(a, b);
                        painter.rect_filled(rect, 0., accent.gamma_multiply(0.22));
                        painter.rect_stroke(rect, 0., stroke, egui::StrokeKind::Middle);
                    } else {
                        painter.line_segment([a, b], stroke);
                    }
                }
                let measurement = if self.tool == Tool::Ruler {
                    self.start.map(|a| (a, self.position)).or(self.ruler)
                } else if self.tool == Tool::Box || self.tool == Tool::Move {
                    self.start.map(|a| (a, self.position))
                } else {
                    self.ruler
                };
                if let Some((first, last)) = measurement {
                    let a = self.camera.screen(r, xy(first));
                    let b = self.camera.screen(r, xy(last));
                    let d = xy(last);
                    let dx = (d[0] - first.x as f64) * self.um();
                    let dy = (d[1] - first.y as f64) * self.um();
                    let label = if self.tool == Tool::Box {
                        format!("{:.4} × {:.4} µm", dx.abs(), dy.abs())
                    } else {
                        painter.line_segment([a, b], stroke);
                        painter.circle_filled(a, 3., accent);
                        painter.circle_filled(b, 3., accent);
                        format!("{:.4} µm   Δx {dx:.4}   Δy {dy:.4}", dx.hypot(dy))
                    };
                    let pos = a.lerp(b, 0.5) - vec2(0., 17.);
                    let g = painter.layout_no_wrap(label, FontId::monospace(13.), accent);
                    painter.rect_filled(
                        Rect::from_center_size(pos, g.size() + vec2(14., 8.)),
                        4.,
                        crate::theme::color(ui, BG),
                    );
                    painter.galley(pos - g.size() / 2., g, accent);
                }
                if let Some(probe) = &mut self.probe {
                    probe.paint(&painter, r, self.camera);
                }
                self.review
                    .locator
                    .paint(&painter, r, self.camera, self.um());
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canvas_labels_are_backed_in_both_themes_without_changing_scale() {
        let ctx = Context::default();
        let mut app = App::demo();
        app.fit = false;
        app.camera.zoom = 2.;
        for dark in [false, true] {
            crate::theme::Appearance::load(None, Some(dark)).configure(&ctx);
            let out = ctx.run(Default::default(), |ctx| app.canvas(ctx));
            let mut count = 0;
            for pair in out.shapes.windows(2) {
                if let (egui::Shape::Rect(rect), egui::Shape::Text(text)) =
                    (&pair[0].shape, &pair[1].shape)
                    && rect.fill == crate::theme::tones(dark).bg
                    && (text.galley.text().contains("   /   ")
                        || text.galley.text().ends_with("µm")
                        || text.galley.text().ends_with("nm"))
                {
                    assert!(
                        rect.rect
                            .contains_rect(Rect::from_min_size(text.pos, text.galley.size()))
                    );
                    count += 1;
                }
            }
            assert_eq!(count, 2);
            assert_eq!(app.camera.zoom, 2.);
        }
    }
    #[test]
    fn fit_tracks_viewport_until_manual_navigation() {
        let mut app = App::demo();
        let ctx = Context::default();
        let draw = |app: &mut App, size| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.canvas(ctx));
        };
        draw(&mut app, vec2(1200., 900.));
        let original = app.camera.zoom;
        draw(&mut app, vec2(600., 450.));
        assert!(app.camera.zoom < original);
        app.fit = false;
        app.camera.zoom = original * 3.;
        draw(&mut app, vec2(1100., 700.));
        assert_eq!(app.camera.zoom, original * 3.);
    }

    #[test]
    fn box_move_delete_and_undo_use_the_active_cell() {
        let mut app = App::from_doc(Editor::blank().into_document(), "test".into());
        let p = Point { x: 10, y: 20 };
        let q = Point { x: 110, y: 90 };
        app.set_tool(Tool::Box);
        app.click(None, q, false);
        app.click(None, p, false);
        app.set_tool(Tool::Move);
        app.click(Some(Element::Rectangle(0)), p, false);
        app.click(None, q, false);
        assert_eq!(
            app.editor.document().layout().cells[&app.cell].shapes[0]
                .rect
                .min,
            q
        );
        app.click(Some(Element::Rectangle(0)), q, false);
        app.delete();
        assert!(app.editor.document().summaries()[&app.cell].bbox.is_none());
        app.undo();
        app.undo();
        app.undo();
        assert!(!app.dirty);
    }

    #[test]
    fn demo_geometry_and_layer_visibility_are_reflected_in_view() {
        let ctx = Context::default();
        let mut app = App::demo();
        let render = |app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., 800.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |c| {
                app.panels(c);
                app.canvas(c);
            });
        };
        render(&mut app);
        render(&mut app);
        assert_eq!(app.count, 830);
        assert!(!app.limited);
        for s in app.layers.values_mut() {
            s.visible = false;
        }
        render(&mut app);
        assert_eq!(app.count, 0);
    }
}
