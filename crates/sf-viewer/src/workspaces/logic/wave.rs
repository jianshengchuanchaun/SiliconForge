use super::*;
use egui::{Align2, FontId, Stroke, pos2, vec2};

pub(super) fn show(ui: &mut Ui, signals: &[Value]) {
    let count = signals[0]["values"].as_array().map_or(0, Vec::len).min(32);
    if count == 0 {
        return;
    }
    let key = ui.id().with("sample");
    let mut cursor = ui
        .data(|d| d.get_temp::<usize>(key).unwrap_or(0))
        .min(count - 1);
    let fg = ui.visuals().text_color();
    let grid = crate::theme::color(ui, STROKE);
    let muted = crate::theme::color(ui, MUTED);
    let step = 52.;
    let label = 176.;
    let row = 26.;
    let width = label + step * count as f32;
    egui::ScrollArea::both()
        .max_height(188.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let (rect, response) = ui.allocate_exact_size(
                vec2(width, row * (signals.len() + 1) as f32),
                egui::Sense::click_and_drag(),
            );
            let left = rect.left() + label;
            if let Some(pos) = response.interact_pointer_pos()
                && pos.x >= left
            {
                cursor = (((pos.x - left) / step) as usize).min(count - 1);
                ui.data_mut(|d| d.insert_temp(key, cursor));
            }
            let p = ui.painter_at(rect);
            let font = FontId::monospace(12.);
            p.text(
                rect.left_top() + vec2(3., row / 2.),
                Align2::LEFT_CENTER,
                format!("Cycle {}   HEX", cursor + 1),
                font.clone(),
                fg,
            );
            for i in 0..count {
                let x = left + step * i as f32;
                if i == cursor {
                    p.rect_filled(
                        egui::Rect::from_min_max(
                            pos2(x, rect.top()),
                            pos2(x + step, rect.bottom()),
                        ),
                        0.,
                        crate::theme::color(ui, ACCENT).linear_multiply(0.14),
                    );
                }
                p.line_segment(
                    [pos2(x, rect.top()), pos2(x, rect.bottom())],
                    Stroke::new(1.0_f32, grid),
                );
                p.text(
                    pos2(x + step / 2., rect.top() + row / 2.),
                    Align2::CENTER_CENTER,
                    (i + 1).to_string(),
                    font.clone(),
                    muted,
                );
            }
            for (index, signal) in signals.iter().enumerate() {
                let direction = signal["direction"].as_str().unwrap_or_default();
                let color = crate::theme::color(
                    ui,
                    match direction {
                        "input" => BLUE,
                        "rtl" => WARN,
                        _ => ACCENT,
                    },
                );
                let stroke = Stroke::new(1.45_f32, color);
                let y = rect.top() + row * (index as f32 + 1.5);
                let title = signal["name"].as_str().unwrap_or("?");
                let val = signal["values"][cursor].as_str().unwrap_or("?");
                let role = match direction {
                    "input" => "IN",
                    "rtl" => "REF",
                    _ => "OUT",
                };
                let name = format!("{role} {title}  {val}");
                let clip = egui::Rect::from_min_max(
                    pos2(rect.left(), y - row / 2.),
                    pos2(left - 2., y + row / 2.),
                );
                p.with_clip_rect(clip).text(
                    clip.left_center() + vec2(3., 0.),
                    Align2::LEFT_CENTER,
                    &name,
                    font.clone(),
                    fg,
                );
                if response.hover_pos().is_some_and(|pos| clip.contains(pos)) {
                    response.clone().on_hover_text(name);
                }
                let mut previous = None;
                for i in 0..count {
                    let v = signal["values"][i].as_str().unwrap_or("?");
                    let x = left + i as f32 * step;
                    if signal["width"] == 1 && matches!(v, "0" | "1") {
                        let yy = y + if v == "1" { -7. } else { 7. };
                        if let Some(last) = previous {
                            p.line_segment([pos2(x, last), pos2(x, yy)], stroke);
                        }
                        p.line_segment([pos2(x, yy), pos2(x + step, yy)], stroke);
                        previous = Some(yy);
                    } else {
                        for dy in [-9., 9.] {
                            p.add(egui::Shape::line(
                                vec![
                                    pos2(x, y),
                                    pos2(x + 3., y + dy),
                                    pos2(x + step - 3., y + dy),
                                    pos2(x + step, y),
                                ],
                                stroke,
                            ));
                        }
                        let short = if v.len() > 6 {
                            format!(
                                "…{}",
                                v.chars()
                                    .rev()
                                    .take(5)
                                    .collect::<Vec<_>>()
                                    .into_iter()
                                    .rev()
                                    .collect::<String>()
                            )
                        } else {
                            v.to_owned()
                        };
                        p.text(
                            pos2(x + step / 2., y),
                            Align2::CENTER_CENTER,
                            short,
                            font.clone(),
                            color,
                        );
                        if response.hover_pos().is_some_and(|pt| {
                            pt.x >= x && pt.x < x + step && (pt.y - y).abs() < row / 2.
                        }) {
                            response
                                .clone()
                                .on_hover_text(format!("{title} [ {} ]  0x{v}", i + 1));
                        }
                    }
                }
            }
        });
}
