//! Historical values are read only from small local revision manifests. Never
//! parse a GDS or start an analysis just because a row is highlighted.
use super::*;
use egui::{Rect, pos2};
use serde_json::Value;
use std::io::Read;

#[derive(Default)]
pub(super) struct Summary {
    path: Option<PathBuf>,
    data: Value,
}
fn read(db: &Path) -> Option<Value> {
    if !db.is_absolute() || db.is_symlink() {
        return None;
    }
    for n in (0..=6).rev() {
        let dir = db.join(format!("r{n}"));
        let f = dir.join("manifest.json");
        if !f.exists() {
            continue;
        }
        if dir.is_symlink() || f.is_symlink() || !f.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(f)
            .ok()?
            .take(65537)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > 65536 {
            return None;
        }
        let j: Value = serde_json::from_slice(&bytes).ok()?;
        if j["schema"] != "siliconforge.revision.v1"
            || j["revision"] != n
            || j["data"]["release_allowed"] != false
        {
            return None;
        }
        return Some(j);
    }
    None
}
fn property(ui: &mut Ui, tag: &str, val: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tag).color(palette(ui).muted).size(12.5));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(val).color(color).size(13.)).truncate())
                .on_hover_text(val);
        });
    });
}
fn group(ui: &mut Ui, text: &str) {
    ui.add_space(8.);
    ui.separator();
    ui.add_space(6.);
    theme::section(ui, text);
    ui.add_space(4.);
}
fn demand(ui: &mut Ui, congestion: &Value) {
    let (Some(peaks), Some(cap)) = (
        congestion["peak_demand"].as_array(),
        congestion["track_capacity"].as_array(),
    ) else {
        return;
    };
    if peaks.len() != cap.len() || peaks.is_empty() || peaks.len() > 1024 {
        return;
    }
    let Some(data): Option<Vec<_>> = peaks
        .iter()
        .zip(cap)
        .map(|(v, c)| Some((v.as_u64()?, c.as_u64()?)))
        .collect()
    else {
        return;
    };
    let max = data
        .iter()
        .map(|(a, b)| *a.max(b))
        .max()
        .unwrap_or(1)
        .max(1);
    let p = palette(ui);
    let capacity_color = if ui.visuals().dark_mode {
        p.accent
    } else {
        theme::SHELL_TEXT
    };
    group(ui, "全局布线");
    ui.horizontal_wrapped(|ui| {
        for (name, color) in [("峰值需求", p.muted), ("可用轨道", capacity_color)] {
            let (r, _) = ui.allocate_exact_size(vec2(9., 9.), Sense::hover());
            ui.painter().rect_filled(r, 1, color);
            ui.label(RichText::new(name).size(12.).color(p.muted));
        }
    });
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 96.), Sense::hover());
    let paint = ui.painter();
    let graph = rect.shrink2(vec2(0., 6.));
    let step = graph.width() / data.len() as f32;
    for y in [0., 0.5, 1.] {
        paint.hline(
            graph.x_range(),
            graph.top() + y * graph.height(),
            Stroke::new(1.0_f32, p.border),
        );
    }
    let h = |v: u64| graph.bottom() - v as f32 / max as f32 * graph.height();
    let mut points = Vec::new();
    for (i, &(value, limit)) in data.iter().enumerate() {
        let x = graph.left() + (i as f32 + 0.5) * step;
        let half = (step * 0.33).min(7.);
        let bar = Rect::from_min_max(pos2(x - half, h(value)), pos2(x + half, graph.bottom()));
        paint.rect_filled(
            bar,
            0,
            if value > limit {
                p.bad
            } else {
                p.muted.gamma_multiply(0.73)
            },
        );
        points.push(pos2(x, h(limit)));
    }
    paint.add(egui::Shape::line(
        points,
        Stroke::new(1.4_f32, capacity_color),
    ));
    let hovered = response
        .hover_pos()
        .map(|xy| (((xy.x - graph.left()) / step) as usize).min(data.len() - 1));
    if let Some(i) = hovered {
        let (v, c) = data[i];
        paint.vline(
            graph.left() + (i as f32 + 0.5) * step,
            graph.y_range(),
            Stroke::new(1.0_f32, p.text),
        );
        response.on_hover_text(format!("通道 {}  ·  需求 {v}  ·  容量 {c}", i + 1));
    }
    let excess = data.iter().filter(|(a, b)| a > b).count();
    property(
        ui,
        &format!("{} 个通道", data.len()),
        &format!("超容量 {excess}"),
        if excess > 0 { p.bad } else { p.text },
    );
}

impl Studio {
    pub(super) fn inspector(&mut self, ctx: &Context, cmd: &mut Option<Command>) {
        let sw = ctx.screen_rect().width();
        if self.screen != Screen::Home
            || !self.shell.can_inspect(sw)
            || !self.shell.inspector.unwrap_or(sw >= 1100.)
        {
            return;
        }
        let p = theme::tones(self.appearance.dark);
        let limits = (sw * 0.225).clamp(252., 335.);
        let preview = self.active.is_none();
        let q = self.shell.filter.trim().to_lowercase();
        let preview_i = self
            .catalog
            .items
            .iter()
            .position(|proj| home::matches(proj, self.shell.scope, &q));
        let item = self
            .active
            .as_ref()
            .or_else(|| preview_i.map(|i| &self.catalog.items[i]));
        let Some(item) = item else { return };
        let db = item.db.as_ref();
        let cache = &mut self.shell.summary;
        if cache.path.as_ref() != db {
            cache.path = db.cloned();
            cache.data = db.and_then(|p| read(p)).unwrap_or_default();
        }
        let data = &cache.data["data"];
        let timing = &data["timing"];
        let summary = &data["summary"];
        egui::SidePanel::right("studio.inspector")
            .show_separator_line(self.appearance.dark)
            .resizable(false)
            .exact_width(limits)
            .frame(
                Frame::NONE
                    .fill(if self.appearance.dark { p.panel } else { p.bg })
                    .inner_margin(egui::Margin::symmetric(16, 14)),
            )
            .show(ctx, |ui| {
                if self.appearance.dark {
                    ui.painter().vline(
                        ui.max_rect().left() - 15.5,
                        ui.max_rect().y_range(),
                        Stroke::new(1.0_f32, p.border),
                    );
                } else {
                    let outside = ui.max_rect().expand2(vec2(16., 14.));
                    ui.painter().hline(
                        outside.x_range(),
                        outside.top() + 0.5,
                        Stroke::new(1.0_f32, p.border),
                    );
                }
                ScrollArea::vertical()
                    .id_salt("project.details")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if preview {
                                    "最近工程预览"
                                } else {
                                    "当前工程"
                                })
                                .size(if self.appearance.dark { 13. } else { 15. })
                                .color(if self.appearance.dark {
                                    p.muted
                                } else {
                                    p.text
                                }),
                            );
                            if let Some(n) = cache.data["revision"].as_u64() {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("DB  r{n}"))
                                            .monospace()
                                            .size(12.)
                                            .color(p.accent),
                                    );
                                });
                            }
                        });
                        ui.add_space(if self.appearance.dark { 5. } else { 10. });
                        let title = RichText::new(&item.title).strong().size(16.);
                        if preview {
                            let r = ui
                                .add(egui::Label::new(title).sense(Sense::click()))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("选择工程");
                            if r.clicked() {
                                *cmd = preview_i.map(|i| Command::Recent(i, false));
                            }
                        } else {
                            ui.label(title);
                        }
                        ui.label(RichText::new(&item.subtitle).size(12.5).color(p.muted));
                        ui.add_space(7.);
                        ui.horizontal_wrapped(|ui| {
                            if preview {
                                if ui.add(theme::primary(ui, "选择工程")).clicked() {
                                    *cmd = preview_i.map(|i| Command::Recent(i, false));
                                }
                                if ui.button("打开").clicked() {
                                    *cmd = preview_i.map(|i| Command::Recent(i, true));
                                }
                            } else {
                                if ui.add(theme::primary(ui, "验证管理器")).clicked() {
                                    *cmd = Some(Command::Launch(Tool::Verify));
                                }
                                if item.gds.is_some() && ui.button("查看版图").clicked() {
                                    *cmd = Some(Command::Launch(Tool::Layout));
                                }
                            }
                        });
                        if summary.is_object() {
                            group(ui, "实现概要");
                            if let Some(top) = summary["top"].as_str() {
                                property(ui, "顶层模块", top, p.text);
                            }
                            for (k, name) in
                                [("active_count", "有源单元"), ("signal_count", "信号数")]
                            {
                                if let Some(n) = summary[k].as_u64() {
                                    property(ui, name, &count(n), p.text);
                                }
                            }
                            if let Some(n) = timing["clock_tree"]["sinks"].as_u64() {
                                property(ui, "时钟负载", &count(n), p.text);
                            }
                            demand(ui, &summary["global_route"]["congestion"]);
                        }
                        if let Some(list) = timing["corners"].as_array().filter(|l| !l.is_empty()) {
                            group(ui, "布线后时序 · WNS");
                            if let Some(period) = timing["period_ns"].as_f64().filter(|v| *v > 0.) {
                                property(ui, "时钟周期", &format!("{period:.2} ns"), p.text);
                            }
                            ui.add_space(2.);
                            let rows = |ui: &mut Ui, values: [String; 3], colors: [Color32; 3]| {
                                let (rect, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 19.),
                                    Sense::hover(),
                                );
                                for (i, v) in values.iter().enumerate() {
                                    let x = rect.left() + rect.width() * [0., 0.66, 1.][i];
                                    let align = if i == 0 {
                                        Align2::LEFT_CENTER
                                    } else {
                                        Align2::RIGHT_CENTER
                                    };
                                    ui.painter().text(
                                        pos2(x, rect.center().y),
                                        align,
                                        v,
                                        FontId::proportional(12.5),
                                        colors[i],
                                    );
                                }
                            };
                            rows(
                                ui,
                                ["温度".into(), "建立 / ns".into(), "保持 / ps".into()],
                                [p.muted; 3],
                            );
                            for j in list.iter().take(12) {
                                if let (Some(temp), Some(a), Some(b)) = (
                                    j["nominal_c"].as_f64(),
                                    j["setup_ns"].as_f64(),
                                    j["hold_ns"].as_f64(),
                                ) {
                                    let tone = |v| if v >= 0. { p.good } else { p.bad };
                                    rows(
                                        ui,
                                        [
                                            format!("{temp:.0} °C"),
                                            format!("{a:+.3}"),
                                            format!("{:+.2}", b * 1000.),
                                        ],
                                        [p.text, tone(a), tone(b)],
                                    );
                                }
                            }
                        }
                        group(ui, "工程文件");
                        for (label, path) in [
                            ("RTL", item.project.as_ref()),
                            ("DB", item.db.as_ref()),
                            ("GDS", item.gds.as_ref()),
                            ("报告", item.review.as_ref()),
                        ] {
                            if let Some(path) = path {
                                let value = path.to_string_lossy();
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        vec2(34., 19.),
                                        egui::Label::new(
                                            RichText::new(label).size(12.).color(p.muted),
                                        ),
                                    );
                                    let name =
                                        path.file_name().unwrap_or_default().to_string_lossy();
                                    if ui
                                        .add(
                                            egui::Label::new(
                                                RichText::new(name)
                                                    .size(12.5)
                                                    .color(crate::theme::color(ui, SKY)),
                                            )
                                            .truncate()
                                            .sense(Sense::click()),
                                        )
                                        .on_hover_text(format!("{value}\n点击复制路径"))
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(value.into_owned());
                                    }
                                });
                            }
                        }
                        ui.add_space(9.);
                        ui.label(
                            RichText::new("仅显示本地记录，签核需人工复核。")
                                .color(p.muted)
                                .size(12.),
                        );
                    });
            });
    }
}
