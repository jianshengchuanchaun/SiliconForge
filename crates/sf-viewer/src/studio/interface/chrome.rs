use super::*;
use egui::{Key, Pos2, Rect};

pub(super) fn nav_width(width: f32, wide: bool, dark: bool) -> f32 {
    if !wide {
        49.
    } else if dark {
        175.
    } else {
        ((width - 1060.) * 0.25 + 180.).clamp(180., 320.).round()
    }
}

fn paper(ui: &Ui, bounds: Rect) {
    let mut mesh = egui::Mesh::default();
    for (y, c) in [
        (bounds.top(), theme::SHELL_TOP),
        (bounds.top() + bounds.height() * 0.48, theme::SHELL_TOP),
        (bounds.bottom(), theme::SHELL_BASE),
    ] {
        mesh.colored_vertex(egui::pos2(bounds.left(), y), c);
        mesh.colored_vertex(egui::pos2(bounds.right(), y), c);
    }
    for n in [0, 2] {
        mesh.add_triangle(n, n + 1, n + 2);
        mesh.add_triangle(n + 2, n + 1, n + 3);
    }
    ui.painter().add(mesh);
}

fn nav_item(
    ui: &mut Ui,
    tool: Option<Tool>,
    name: &str,
    hint: &str,
    active: bool,
    wide: bool,
) -> bool {
    let p = palette(ui);
    let light = !ui.visuals().dark_mode;
    let roomy = light && wide && ui.ctx().screen_rect().height() >= 840.;
    let (rect, r) = ui.allocate_exact_size(
        vec2(ui.available_width(), if roomy { 34. } else { 30. }),
        Sense::click(),
    );
    let hot = r.hovered() || r.has_focus();
    let paint = ui.painter();
    if active || hot {
        let fill = match (light, active) {
            (true, true) => theme::SHELL_SELECTION,
            (true, false) => Color32::from_black_alpha(9),
            (false, true) => p.selected,
            (false, false) => p.hover,
        };
        paint.rect_filled(rect, if light { 10 } else { 6 }, fill);
    }
    if r.has_focus() {
        paint.rect_stroke(rect, 6, Stroke::new(1.0_f32, p.accent), StrokeKind::Inside);
    }
    let center = if wide {
        rect.left_center() + vec2(18., 0.)
    } else {
        rect.center()
    };
    let fg = if active {
        p.accent
    } else if hot {
        p.text
    } else if light {
        theme::SHELL_TEXT
    } else {
        p.muted
    };
    let icon = if light && active {
        theme::SHELL_INK
    } else {
        fg
    };
    if let Some(t) = tool {
        icons::draw(paint, center, t, icon)
    } else {
        for x in [-7.5, 1.5] {
            for y in [-7.5, 1.5] {
                let tile = Rect::from_min_size(center + vec2(x, y), vec2(6., 6.));
                if light && active {
                    paint.rect(
                        tile,
                        2,
                        theme::SHELL_PINK,
                        Stroke::new(0.75_f32, icon),
                        StrokeKind::Inside,
                    );
                } else {
                    paint.rect_stroke(tile, 1, Stroke::new(1.3_f32, icon), StrokeKind::Inside);
                }
            }
        }
    }
    if wide {
        paint.text(
            rect.left_center() + vec2(37., 0.),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(if light { 14.5 } else { 13.5 }),
            if light {
                fg
            } else if active {
                p.accent
            } else {
                p.text
            },
        );
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{name} · {hint}"))
        .clicked()
}

fn group(ui: &mut Ui, wide: bool, name: &str) {
    ui.add_space(7.);
    if wide {
        ui.horizontal(|ui| {
            ui.add_space(5.);
            ui.label(RichText::new(name).size(12.).color(palette(ui).muted));
        });
        ui.add_space(3.);
    } else {
        ui.separator();
    }
}

fn loupe(ui: &Ui, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    ui.painter().circle_stroke(c - vec2(1.5, 1.5), 5., stroke);
    ui.painter()
        .line_segment([c + vec2(2., 2.), c + vec2(6.5, 6.5)], stroke);
}
pub(super) fn search_icon(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(16., 20.), Sense::hover());
    loupe(ui, r.center(), palette(ui).muted);
}
fn palette_button(ui: &mut Ui, width: f32) -> bool {
    let dark = ui.visuals().dark_mode;
    let (rect, r) =
        ui.allocate_exact_size(vec2(width, if dark { 27. } else { 31. }), Sense::click());
    let p = palette(ui);
    let hot = r.hovered() || r.has_focus();
    ui.painter().rect(
        rect,
        if dark { 6 } else { 16 },
        if dark {
            if hot { p.hover } else { p.panel }
        } else if hot {
            p.bg
        } else {
            theme::SHELL_TOP
        },
        Stroke::new(
            1.0_f32,
            if hot {
                p.accent
            } else if dark {
                p.border
            } else {
                Color32::from_gray(218)
            },
        ),
        StrokeKind::Inside,
    );
    loupe(ui, rect.left_center() + vec2(15., 0.), p.muted);
    ui.painter().text(
        rect.left_center() + vec2(31., 0.),
        Align2::LEFT_CENTER,
        "搜索工具或工程",
        FontId::proportional(13.),
        p.muted,
    );
    ui.painter().text(
        rect.right_center() - vec2(10., 0.),
        Align2::RIGHT_CENTER,
        "Ctrl K",
        FontId::monospace(12.),
        p.muted,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("命令面板   Ctrl + K")
        .clicked()
}
fn rail_button(ui: &mut Ui, expanded: bool) -> bool {
    let (r, res) = ui.allocate_exact_size(vec2(28., 26.), Sense::click());
    let p = palette(ui);
    if res.hovered() || res.has_focus() {
        ui.painter().rect_filled(r, 3, p.hover);
    }
    let b = Rect::from_center_size(r.center(), vec2(16., 14.));
    let stroke = Stroke::new(1.35_f32, if expanded { p.text } else { p.muted });
    ui.painter().rect_stroke(b, 2, stroke, StrokeKind::Inside);
    ui.painter().vline(b.left() + 5.5, b.y_range(), stroke);
    res.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("展开或收起导航   Ctrl + B")
        .clicked()
}

impl Studio {
    pub(super) fn chrome(&mut self, ctx: &Context, cmd: &mut Option<Command>) {
        let p = theme::tones(self.appearance.dark);
        let sw = ctx.screen_rect().width();
        let docked = self.chat.open && !self.chat_center();
        let wide = self
            .shell
            .rail
            .unwrap_or(sw >= if docked { 1230. } else { 1070. })
            && sw >= if docked { 1120. } else { 820. };
        let dark = self.appearance.dark;
        let rail_width = nav_width(sw, wide, dark);
        if self.loading.is_none() && !ctx.wants_keyboard_input() && !self.shell.switcher.visible() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::B)) {
                self.shell.rail = Some(!wide);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::K)) {
                self.shell.switcher.open();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::O)) {
                *cmd = Some(Command::Pick);
            }
        }
        egui::TopBottomPanel::top("studio.header")
            .show_separator_line(dark)
            .exact_height(45.)
            .frame(
                Frame::NONE
                    .fill(if dark { p.bg } else { theme::SHELL_TOP })
                    .inner_margin(egui::Margin::symmetric(12, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(44.);
                    let (r, mark) = ui.allocate_exact_size(vec2(28., 32.), Sense::click());
                    icons::mark(
                        ui.painter(),
                        r.center(),
                        p.accent,
                        if dark { p.accent } else { theme::SHELL_PINK },
                    );
                    if mark.on_hover_text("返回工作台").clicked() {
                        *cmd = Some(Command::Home)
                    }
                    if sw > 730. {
                        ui.label(
                            RichText::new("SiliconForge")
                                .size(17.)
                                .strong()
                                .color(p.text),
                        );
                        ui.label(RichText::new("Studio").size(17.).color(p.muted));
                        ui.add_space(6.);
                    }
                    if rail_button(ui, wide) {
                        self.shell.rail = Some(!wide);
                    }
                    let (dirty, back) = (
                        self.app.dirty,
                        self.app.source_path.is_some() || self.app.dirty,
                    );
                    let busy = self.tasks.busy() || self.closure.busy();
                    if sw >= 800. {
                        let width = (sw * 0.29).clamp(180., 412.).min((sw - 685.).max(144.));
                        ui.add_space((sw * 0.5 - ui.cursor().min.x - width * 0.5 - 10.).max(0.));
                        if palette_button(ui, width) {
                            self.shell.switcher.open();
                        }
                    } else if ui.button("搜索").clicked() {
                        self.shell.switcher.open();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let text = if self.appearance.dark {
                            "浅色模式"
                        } else {
                            "深色模式"
                        };
                        if ui
                            .add(Button::new(text).frame(false))
                            .on_hover_text("切换深浅主题并保存")
                            .clicked()
                        {
                            *cmd = Some(Command::ToggleTheme);
                        }
                        ui.separator();
                        ui.scope(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.;
                            for (label, mode) in [("Agent 模式", true), ("工程师模式", false)]
                            {
                                let on = self.agent == mode;
                                let b = Button::new(RichText::new(label).color(if on {
                                    p.accent
                                } else {
                                    p.muted
                                }))
                                .selected(on)
                                .frame(on)
                                .corner_radius(6)
                                .stroke(Stroke::NONE)
                                .min_size(vec2(82., 27.));
                                if ui.add(b).clicked() {
                                    *cmd = Some(Command::Mode(mode));
                                }
                            }
                        });
                        if !self.chat_center()
                            && super::super::chat_button(ui, self.chat.open, sw >= 1040.)
                        {
                            self.chat.toggle();
                        }
                        if busy && sw >= 1220. {
                            if ui.button("运行中").clicked() {
                                *cmd = Some(Command::Launch(if self.closure.busy() {
                                    Tool::Closure
                                } else {
                                    Tool::Flow
                                }));
                            }
                            ui.spinner();
                        }
                        if back
                            && sw >= if busy { 1450. } else { 1200. }
                            && ui
                                .button(if dirty {
                                    "返回版图 *"
                                } else {
                                    "返回版图"
                                })
                                .clicked()
                        {
                            *cmd = Some(Command::BackToCanvas);
                        }
                    });
                });
                if dark {
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        ui.max_rect().bottom() - 0.5,
                        Stroke::new(1.0_f32, p.border),
                    );
                }
            });
        egui::TopBottomPanel::bottom("studio.status")
            .show_separator_line(dark)
            .exact_height(25.)
            .frame(
                Frame::NONE
                    .fill(if dark { p.panel } else { p.bg })
                    .inner_margin(egui::Margin::symmetric(12, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(24.);
                    if !dark {
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            ui.max_rect().top() + 0.5,
                            Stroke::new(1.0_f32, p.border),
                        );
                    }
                    let (r, _) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3., p.muted);
                    ui.label(RichText::new("本地工作区").size(12.).color(p.muted));
                    if (self.tasks.busy() || self.closure.busy())
                        && ui.small_button("任务运行中").clicked()
                    {
                        *cmd = Some(Command::Launch(if self.tasks.busy() {
                            Tool::Flow
                        } else {
                            Tool::Closure
                        }));
                    }
                    if let Some(item) = &self.active
                        && sw > 820.
                    {
                        ui.separator();
                        ui.allocate_ui_with_layout(
                            vec2((ui.available_width() - 285.).clamp(85., 440.), 22.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&item.title).size(12.).color(p.text),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&item.title);
                            },
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .monospace()
                                .size(12.)
                                .color(p.muted),
                        );
                        ui.separator();
                        ui.label(RichText::new("发布前需人工复核").size(12.).color(p.muted));
                        if sw > 1000. {
                            ui.separator();
                            let pct = (ctx.zoom_factor() * 100.).round();
                            if ui
                                .add(
                                    Button::new(
                                        RichText::new(format!("{pct:.0}%"))
                                            .size(12.)
                                            .color(p.muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Ctrl + 加号 / 减号调整界面大小，点击恢复 100%")
                                .clicked()
                            {
                                ctx.set_zoom_factor(1.);
                            }
                        }
                    });
                });
            });
        egui::SidePanel::left("studio.nav")
            .show_separator_line(dark)
            .resizable(false)
            .exact_width(rail_width)
            .frame(
                Frame::NONE
                    .fill(if dark { p.panel } else { theme::SHELL_TOP })
                    .inner_margin(egui::Margin::symmetric(7, 7)),
            )
            .show(ctx, |ui| {
                if !dark {
                    paper(ui, ui.max_rect().expand(7.));
                }
                ScrollArea::vertical()
                    .id_salt("tools")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.;
                        if nav_item(
                            ui,
                            None,
                            "工作台",
                            "最近工程",
                            self.screen == Screen::Home,
                            wide,
                        ) {
                            *cmd = Some(Command::Home);
                        }
                        let busy = self.tasks.busy() || self.closure.busy();
                        if (self.app.source_path.is_some() || self.app.dirty)
                            && sw < if busy { 1450. } else { 1200. }
                            && nav_item(
                                ui,
                                Some(Tool::Layout),
                                if self.app.dirty {
                                    "返回版图 *"
                                } else {
                                    "返回版图"
                                },
                                "回到已打开的画布",
                                false,
                                wide,
                            )
                        {
                            *cmd = Some(Command::BackToCanvas);
                        }
                        let active = |tool| match tool {
                            Tool::Module(m) => self.screen == Screen::Module(m),
                            Tool::Verify => self.screen == Screen::Verify,
                            Tool::Agent => self.screen == Screen::Flow && self.agent,
                            Tool::Flow => self.screen == Screen::Flow && !self.agent,
                            Tool::Closure => self.screen == Screen::Closure,
                            _ => false,
                        };
                        let mut item = |ui: &mut Ui, t: Tool, title: &str, help: &str| {
                            if nav_item(ui, Some(t), title, help, active(t), wide) {
                                *cmd = Some(Command::Launch(t));
                            }
                        };
                        item(ui, Tool::Db, "设计数据库", "Design DB");
                        item(ui, Tool::Agent, "Agent 中心", "对话、任务、连接与记录");
                        group(ui, wide, "设计实现");
                        for &(t, name, hint, ..) in &TOOLS[..7] {
                            item(ui, t, name, hint);
                        }
                        group(ui, wide, "分析与验证");
                        for &(t, name, hint, ..) in &TOOLS[7..9] {
                            item(ui, t, name, hint);
                        }
                        item(ui, Tool::Closure, "自动修复与收敛", "Auto repair");
                        item(ui, Tool::Review, "人工复核", "Human Review");
                        group(ui, wide, "工具");
                        item(ui, Tool::Pdk, "工艺库", "PDK Manager");
                        item(ui, Tool::Flow, "运行流程", "分步或自动运行");
                        item(ui, Tool::Assistant, "AI 讨论", "模型与几何复核");
                        item(ui, Tool::Netlist, "网表实现", "Netlist");
                        item(ui, Tool::Row, "单元行", "Standard-cell row");
                        item(ui, Tool::RtlFlow, "RTL 验证流程", "RTL checks");
                    });
                if dark {
                    ui.painter().vline(
                        ui.max_rect().right() + 6.5,
                        ui.max_rect().y_range(),
                        Stroke::new(1.0_f32, p.border),
                    );
                }
            });
    }
}
