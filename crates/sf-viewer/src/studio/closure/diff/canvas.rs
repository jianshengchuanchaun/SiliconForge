use super::*;
use egui::{Align2, Color32, FontId, Mesh, Rect, Stroke, StrokeKind, Vec2};
use sf_agent::layout_diff::Mark;
use sf_core::Point;

fn project(camera: Camera, canvas: Rect, [x, y, r, t]: Bounds) -> Rect {
    Rect::from_two_pos(
        camera.screen(canvas, [f64::from(x), f64::from(y)]),
        camera.screen(canvas, [f64::from(r), f64::from(t)]),
    )
}

fn fit(camera: &mut Camera, area: Bounds, size: Vec2) {
    let [x, y, r, t] = area.map(i64::from);
    camera.fit(
        Some(sf_core::Rect {
            min: Point { x, y },
            max: Point { x: r, y: t },
        }),
        size,
    );
}

fn push(mesh: &mut Mesh, clip: Rect, b: Rect, pixels: f32, c: Color32) {
    if !clip.intersects(b) {
        return;
    }
    let r = Rect::from_center_size(b.center(), b.size().max(Vec2::splat(pixels))).intersect(clip);
    if r.is_positive() {
        mesh.add_colored_rect(r, c);
    }
}

fn scale_bar(ui: &Ui, rect: Rect, painter: &egui::Painter, scale: f64) {
    let approx = (rect.width() * 0.20).min(92.) as f64 / scale;
    let decade = 10f64.powf(approx.log10().floor());
    let units = if approx / decade >= 5. {
        5.
    } else if approx / decade >= 2. {
        2.
    } else {
        1.
    } * decade;
    let width = (units * scale) as f32;
    let start = rect.left_bottom() + vec2(13., -12.);
    let end = start + vec2(width, 0.);
    let c = theme::palette(ui);
    let label = if units < 1. {
        format!("{:.1} nm", units * 1000.)
    } else {
        format!("{units:.0} µm")
    };
    painter.rect_filled(
        Rect::from_min_size(start - vec2(5., 24.), vec2(width.max(62.) + 10., 30.)),
        3.,
        c.bg.gamma_multiply(0.92),
    );
    painter.line_segment([start, end], Stroke::new(1.25_f32, c.text));
    for p in [start, end] {
        painter.vline(p.x, (p.y - 3.)..=(p.y + 2.), Stroke::new(1.0_f32, c.text));
    }
    painter.text(
        start - vec2(0., 3.),
        Align2::LEFT_BOTTOM,
        label,
        FontId::monospace(11.),
        c.text,
    );
}

impl View {
    pub(super) fn canvas(&mut self, ui: &mut Ui, size: Vec2) {
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let p = ui.painter_at(rect);
        let dark = ui.visuals().dark_mode;
        let palette = theme::palette(ui);
        p.rect_filled(
            rect,
            3.,
            if dark {
                Color32::from_rgb(28, 33, 41)
            } else {
                Color32::from_rgb(245, 248, 250)
            },
        );
        if let Some(b) = self.fit.take() {
            fit(&mut self.camera, b, size);
        }
        let mouse = response.hover_pos();
        if let Some(point) = mouse {
            let dy = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
            if dy != 0. {
                self.camera.zoom_at(
                    rect,
                    point,
                    (f64::from(dy).clamp(-500., 500.) * 0.0045).exp(),
                );
            }
        }
        if response.dragged() {
            self.camera.pan(response.drag_delta());
        }
        let camera = self.camera;
        let to_screen = |b| project(camera, rect, b);
        let mut mesh = Mesh::default();
        let sites = if dark {
            Color32::from_rgb(55, 64, 73)
        } else {
            Color32::from_rgb(215, 223, 230)
        };
        let backdrop = if self.mode == Mode::New {
            &self.data.candidate_active_sites
        } else {
            &self.data.active_sites
        };
        for site in backdrop {
            push(&mut mesh, rect, to_screen(*site), 0.7, sites);
        }
        let [old, new] = colors(dark);
        let mut nearest = None;
        let mut score = 4.5_f32;
        for selected in [false, true] {
            if selected && self.selected.is_none() {
                break;
            }
            for &i in &self.index {
                if selected != (self.selected == Some(i)) {
                    continue;
                }
                let change = &self.data.changes[i];
                let show = |b: &Mark| to_screen(b.rect);
                if selected {
                    for m in &change.common {
                        push(&mut mesh, rect, show(m), 1.8, palette.muted);
                    }
                }
                for (marks, c, mode) in [
                    (&change.removed, old, Mode::Base),
                    (&change.added, new, Mode::New),
                ] {
                    if self.mode != Mode::Overlay && self.mode != mode {
                        continue;
                    }
                    let tint = if selected {
                        c
                    } else if self.selected.is_some() {
                        c.gamma_multiply(0.19)
                    } else if camera.zoom < 0.004 {
                        c.gamma_multiply(0.51)
                    } else {
                        c.gamma_multiply(0.80)
                    };
                    for m in marks {
                        let b = show(m);
                        if !rect.intersects(b) {
                            continue;
                        }
                        // The old track remains just visible when two subpixel
                        // centerlines coincide. Stored coordinates never move.
                        let width = if selected && mode == Mode::Base {
                            4.2
                        } else if selected {
                            2.6
                        } else {
                            1.
                        };
                        push(&mut mesh, rect, b, width, tint);
                        if let Some(pos) = mouse {
                            let distance = b.distance_to_pos(pos);
                            if distance < score {
                                nearest = Some((i, *m));
                                score = distance;
                            }
                        }
                    }
                }
            }
        }
        p.add(egui::Shape::mesh(mesh));
        for (die, stroke, mode) in [
            (self.data.base.die, old, Mode::Base),
            (self.data.candidate.die, new, Mode::New),
        ] {
            if self.mode != Mode::Overlay && self.mode != mode {
                continue;
            }
            let c = if self.data.base.die == self.data.candidate.die {
                palette.muted
            } else {
                stroke
            };
            p.rect_stroke(
                to_screen(die),
                0.,
                Stroke::new(1.0_f32, c),
                StrokeKind::Inside,
            );
        }
        if self.index.is_empty() && self.query.is_empty() {
            let label = match self.group {
                Group::Net => "两版顶层布线一致",
                Group::Cell => "两版有源实例一致",
                Group::Site => "两版辅助位置一致",
            };
            let box_rect = Rect::from_center_size(rect.center(), vec2(175., 36.));
            p.rect_filled(box_rect, 4., palette.bg);
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(14.),
                palette.text,
            );
        }
        scale_bar(
            ui,
            rect,
            &p,
            camera.zoom * f64::from(self.data.dbu_per_micron),
        );
        if let Some((i, mark)) = nearest {
            let b = to_screen(mark.rect).expand(2.);
            p.rect_stroke(
                b,
                0.,
                Stroke::new(1.0_f32, palette.text),
                StrokeKind::Outside,
            );
            if response.clicked() {
                self.select(i, false);
            }
            if response.double_clicked() {
                self.select(i, true);
            }
            let extra = mark
                .layer
                .map_or_else(|| "实例".to_owned(), |[l, t]| format!("{l}/{t}"));
            response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "{}    ·    {extra}\n{:?} DBU\n双击放大",
                    self.data.changes[i].id, mark.rect
                ));
        } else {
            if response.clicked() {
                self.selected = None;
            }
            response.on_hover_cursor(egui::CursorIcon::Grab);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_integer_dbu_fit_pan_and_anchor_zoom() {
        let mut c = Camera::default();
        let b = [2_000_000_000, -1_000_000, 2_000_000_100, -900_000];
        let canvas = Rect::from_min_size(egui::pos2(30., 40.), vec2(620., 410.));
        fit(&mut c, b, canvas.size());
        assert!(canvas.contains_rect(project(c, canvas, b)));
        c.pan(vec2(-11., 15.));
        let anchor = egui::pos2(320., 270.);
        let v = c.world(canvas, anchor);
        c.zoom_at(canvas, anchor, 2.5);
        assert!(c.screen(canvas, v).distance(anchor) < 0.01);
    }
}
