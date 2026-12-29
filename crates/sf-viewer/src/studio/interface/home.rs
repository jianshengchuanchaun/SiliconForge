use super::chrome::search_icon;
use super::*;
use crate::theme::Palette;
use egui::{Rect, pos2};

pub(super) fn matches(p: &Project, scope: usize, q: &str) -> bool {
    (match scope {
        1 => p.project.is_some(),
        2 => p.gds.is_some(),
        3 => p.db.is_some(),
        _ => true,
    }) && q.split_whitespace().all(|word| {
        p.title.to_lowercase().contains(word) || p.subtitle.to_lowercase().contains(word)
    })
}
fn metric(p: Palette, value: Option<&str>) -> (&str, Color32) {
    match value {
        Some("PASS" | "CORRECT") => ("通过", p.good),
        Some("FAIL" | "INCORRECT") => ("失败", p.bad),
        Some("INCONCLUSIVE") => ("待查", p.warn),
        _ => ("—", p.muted),
    }
}
fn numeric(p: Palette, value: Option<u64>) -> (String, Color32) {
    match value {
        Some(0) => ("0".into(), p.good),
        Some(n) => (count(n), p.bad),
        None => ("—".into(), p.muted),
    }
}
struct Cols {
    x: f32,
    step: f32,
    wide: bool,
}
impl Cols {
    fn new(r: Rect, dark: bool) -> Self {
        let wide = r.width() >= 625.;
        let label_space = if wide && !dark { 416. } else { 304. };
        let step = ((r.width() - label_space) / 4.).clamp(61., 100.);
        Self {
            x: r.right() - 48. - if wide { 3.5 * step } else { 1.5 * step },
            step,
            wide,
        }
    }
    fn at(&self, i: usize) -> f32 {
        self.x + i as f32 * self.step
    }
}
fn line(ui: &Ui, rect: Rect, text: &str, size: f32, fg: Color32) {
    if rect.width() < 8. {
        return;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), fg);
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() - vec2(0., galley.size().y * 0.5),
        galley,
        fg,
    );
}
fn header(ui: &mut Ui, width: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(width, 31.), Sense::hover());
    let cols = Cols::new(r, ui.visuals().dark_mode);
    let p = palette(ui);
    if ui.visuals().dark_mode {
        ui.painter().rect_filled(r, 0, p.panel);
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1.0_f32, p.border));
    }
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, p.border));
    ui.painter().text(
        r.left_center() + vec2(14., 0.),
        Align2::LEFT_CENTER,
        "工程 / 最近记录",
        FontId::proportional(12.),
        p.muted,
    );
    let names: &[&str] = if cols.wide {
        &["DRC", "LVS", "ERC", "STA"]
    } else {
        &["DRC", "LVS"]
    };
    for (i, text) in names.iter().enumerate() {
        ui.painter().text(
            pos2(cols.at(i), r.center().y),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(12.),
            p.muted,
        );
    }
}
fn project_row(
    ui: &mut Ui,
    project: &Project,
    i: usize,
    width: f32,
    selected: bool,
    sta: Option<&str>,
) -> Option<Command> {
    let p = palette(ui);
    let (r, _) = ui.allocate_exact_size(vec2(width, 49.), Sense::hover());
    let c = Cols::new(r, ui.visuals().dark_mode);
    let open = ui.interact(
        r.with_min_x(r.right() - 44.),
        ui.id().with(("open", i)),
        Sense::click(),
    );
    let select = ui.interact(
        r.with_max_x(r.right() - 44.),
        ui.id().with(("recent", i)),
        Sense::click(),
    );
    let hot = select.hovered() || open.hovered() || select.has_focus() || open.has_focus();
    let paint = ui.painter();
    let dark = ui.visuals().dark_mode;
    if hot || selected {
        if dark {
            paint.rect_filled(r, 0, if selected { p.selected } else { p.hover });
        } else {
            paint.rect_filled(
                r.shrink2(vec2(0., 2.)),
                9,
                if selected {
                    theme::SHELL_SELECTION
                } else {
                    p.panel
                },
            );
        }
    }
    if selected {
        let line = if dark { r } else { r.shrink2(vec2(4., 13.)) };
        paint.rect_filled(
            egui::Rect::from_min_size(line.min, vec2(if dark { 3. } else { 2. }, line.height())),
            if dark { 0 } else { 1 },
            if dark { p.accent } else { theme::SHELL_INK },
        );
    }
    paint.hline(
        if dark {
            r.x_range()
        } else {
            r.shrink2(vec2(9., 0.)).x_range()
        },
        r.bottom() - 0.5,
        Stroke::new(
            1.0_f32,
            if dark {
                p.border
            } else {
                Color32::from_gray(239)
            },
        ),
    );
    if open.has_focus() || select.has_focus() {
        paint.rect_stroke(
            if select.has_focus() {
                select.rect
            } else {
                open.rect
            },
            2,
            Stroke::new(1.0_f32, p.accent),
            StrokeKind::Inside,
        );
    }
    let tool = if project.db.is_some() {
        Tool::Module(Module::Synthesis)
    } else if project.gds.is_some() {
        Tool::Layout
    } else {
        Tool::Module(Module::Rtl)
    };
    icons::draw(
        paint,
        r.left_center() + vec2(22., 0.),
        tool,
        if selected { p.accent } else { p.muted },
    );
    let text_rect = r
        .with_min_x(r.left() + 42.)
        .with_max_x(c.x - 0.5 * c.step - 8.);
    let y = r.center().y;
    line(
        ui,
        text_rect.with_max_y(y + 7.),
        &project.title,
        if dark { 14. } else { 14.5 },
        if selected { p.accent } else { p.text },
    );
    let sub = if project.subtitle.is_empty() {
        "本地工程"
    } else {
        &project.subtitle
    };
    line(
        ui,
        text_rect.with_min_y(y - 3.),
        sub,
        if dark { 12. } else { 12.5 },
        p.muted,
    );
    let (lvs, lc) = metric(p, project.lvs.as_deref());
    let (time, tc) = metric(p, sta.or(project.sta.as_deref()));
    let vals = [
        numeric(p, project.drc),
        (lvs.into(), lc),
        numeric(p, project.erc),
        (time.into(), tc),
    ];
    for (n, (text, fg)) in vals.iter().take(if c.wide { 4 } else { 2 }).enumerate() {
        let xx = c.at(n);
        let width = c.step - 4.;
        let size = if text.len() > 8 { 11.5 } else { 13. };
        paint
            .with_clip_rect(
                ui.clip_rect()
                    .intersect(Rect::from_center_size(pos2(xx, y), vec2(width, 28.))),
            )
            .text(
                pos2(xx, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(size),
                *fg,
            );
    }
    let pt = open.rect.center();
    if open.hovered() {
        paint.rect_filled(Rect::from_center_size(pt, vec2(26., 26.)), 3, p.raised);
    }
    let stroke = Stroke::new(1.35_f32, if hot || selected { p.accent } else { p.muted });
    paint.add(egui::Shape::line(
        vec![pt + vec2(-3., -5.), pt + vec2(2., 0.), pt + vec2(-3., 5.)],
        stroke,
    ));
    let hint = project_info(project, sta).0;
    let select = select
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{}\n{}\n{}\n单击选择，双击打开",
            project.title, project.subtitle, hint
        ));
    if open
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("打开工程")
        .clicked()
        || select.double_clicked()
    {
        Some(Command::Recent(i, true))
    } else if select.clicked() {
        Some(Command::Recent(i, false))
    } else {
        None
    }
}
/// Keep the total independent of the current filter. Preserve normal text
/// semantics and leave the badge out of the keyboard focus order.
fn project_count(ui: &mut Ui, total: usize) -> egui::Response {
    let response = theme::count_badge(ui, total);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Label,
            true,
            format!("最近工程共 {total} 项"),
        )
    });
    response.on_hover_text(format!("最近工程共 {total} 项，包含筛选隐藏的工程"))
}

impl Studio {
    pub(super) fn home(&mut self, ui: &mut Ui, cmd: &mut Option<Command>) {
        let p = palette(ui);
        let details = self
            .shell
            .inspector
            .unwrap_or(ui.ctx().screen_rect().width() >= 1100.);
        let dark = ui.visuals().dark_mode;
        Frame::NONE
            .inner_margin(egui::Margin::symmetric(if dark { 18 } else { 13 }, 14))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("最近工程")
                            .strong()
                            .size(if dark { 20. } else { 22. })
                            .color(p.text),
                    );
                    project_count(ui, self.catalog.items.len());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !dark {
                            ui.spacing_mut().item_spacing.x = 16.;
                        }
                        if ui
                            .add(theme::primary(ui, "＋ 打开工程"))
                            .on_hover_text("打开 RTL 工程或 GDS   Ctrl + O")
                            .clicked()
                        {
                            *cmd = Some(Command::Pick);
                        }
                        if ui.add(Button::new("打开数据库").frame(dark)).clicked() {
                            *cmd = Some(Command::BrowseDb);
                        }
                        if ui.add(Button::new("示例工程").frame(dark)).clicked() {
                            *cmd = Some(Command::Sample);
                        }
                    });
                });
                ui.add_space(11.);
                ui.horizontal_wrapped(|ui| {
                    for (n, title) in ["全部", "RTL", "GDS", "设计库"].iter().enumerate() {
                        ui.selectable_value(&mut self.shell.scope, n, *title);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !self.chat.open
                            && self.shell.can_inspect(ui.ctx().screen_rect().width())
                            && ui
                                .selectable_label(details, "详情")
                                .on_hover_text("显示或隐藏工程详情")
                                .clicked()
                        {
                            self.shell.inspector = Some(!details);
                        }
                        if !self.shell.filter.is_empty() && ui.small_button("清除").clicked() {
                            self.shell.filter.clear();
                        }
                        let width = (ui.available_width() - 48.).clamp(70., 200.);
                        let field = egui::TextEdit::singleline(&mut self.shell.filter)
                            .desired_width(width)
                            .hint_text("筛选工程")
                            .margin(egui::Margin::symmetric(8, 5));
                        let r = if dark {
                            let r = ui.add(field);
                            search_icon(ui);
                            r
                        } else {
                            let mut frame = Frame::NONE
                                .corner_radius(15)
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .inner_margin(egui::Margin::symmetric(9, 0))
                                .begin(ui);
                            frame.content_ui.spacing_mut().item_spacing.x = 3.;
                            let r = frame
                                .content_ui
                                .add(field.frame(false).margin(egui::Margin::symmetric(0, 5)));
                            search_icon(&mut frame.content_ui);
                            if r.has_focus() || r.hovered() {
                                frame.frame.stroke.color = p.muted;
                            }
                            frame.end(ui);
                            r
                        };
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.shell.filter.clear();
                        }
                    });
                });
            });
        let q = self.shell.filter.trim().to_lowercase();
        let visible: Vec<_> = self
            .catalog
            .items
            .iter()
            .enumerate()
            .filter(|(_, proj)| matches(proj, self.shell.scope, &q))
            .collect();
        let width = ui.available_width();
        ui.spacing_mut().item_spacing.y = 0.;
        header(ui, width);
        if visible.is_empty() {
            ui.add_space(36.);
            ui.vertical_centered(|ui| {
                ui.heading(if self.catalog.items.is_empty() {
                    "暂无最近工程"
                } else {
                    "没有匹配的工程"
                });
                ui.add_space(10.);
                if self.catalog.items.is_empty() {
                    if ui.button("打开示例工程").clicked() {
                        *cmd = Some(Command::Sample);
                    }
                } else if ui.button("清除筛选").clicked() {
                    self.shell.filter.clear();
                    self.shell.scope = 0;
                }
            });
        } else {
            ScrollArea::vertical()
                .id_salt(("home.projects", self.shell.scope, &q))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (i, item) in visible {
                        let selected = self.active.as_ref().is_some_and(|a| a.id == item.id);
                        if let Some(c) = project_row(
                            ui,
                            item,
                            i,
                            width,
                            selected,
                            self.verification.sta_state(item),
                        ) {
                            *cmd = Some(c);
                        }
                    }
                });
        }
    }
}

#[test]
fn sage_project_count_fits_one_to_four_digits_and_is_display_only() {
    let ctx = Context::default();
    ctx.set_visuals(egui::Visuals::light());
    for n in [0, 2, 24, 999, 1234] {
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = project_count(ui, n);
                assert!(!response.sense.senses_click());
                assert!(response.rect.width() >= response.rect.height());
                if n <= 24 {
                    assert_eq!(response.rect.width(), response.rect.height());
                }
            });
        });
        let badge = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == theme::COUNT_BG => Some(r.rect),
                _ => None,
            })
            .expect("project badge");
        assert!(out.shapes.iter().any(|s|matches!(&s.shape, egui::Shape::Text(t)
            if t.galley.text()==n.to_string() && badge.contains_rect(egui::Rect::from_min_size(t.pos,t.galley.size())))));
    }
}
