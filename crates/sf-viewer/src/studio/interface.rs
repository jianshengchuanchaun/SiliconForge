use super::*;
use crate::{ACCENT, MUTED};
use egui::{
    Align, Align2, Button, Color32, FontId, Frame, Layout, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, vec2,
};

const NAVY: Color32 = Color32::from_rgb(13, 20, 30);
const CARD: Color32 = Color32::from_rgb(24, 35, 49);
const BORDER: Color32 = Color32::from_rgb(47, 63, 81);
const TEXT: Color32 = Color32::from_rgb(231, 240, 249);
const SKY: Color32 = Color32::from_rgb(123, 187, 255);
const LILAC: Color32 = Color32::from_rgb(188, 164, 252);
const GOLD: Color32 = Color32::from_rgb(247, 194, 111);

const TOOLS: [(Tool, &str, &str, &str, Color32); 12] = [
    (
        Tool::Module(Module::Rtl),
        "RTL 编辑",
        "RTL Designer",
        "rtl",
        ACCENT,
    ),
    (
        Tool::Module(Module::Synthesis),
        "逻辑综合",
        "Synthesis",
        "synthesis",
        ACCENT,
    ),
    (
        Tool::Module(Module::Floorplan),
        "布图规划",
        "Floorplan",
        "floorplan",
        SKY,
    ),
    (
        Tool::Module(Module::Placement),
        "单元布局",
        "Placement",
        "placement",
        SKY,
    ),
    (
        Tool::Module(Module::Cts),
        "时钟树",
        "Clock Tree · CTS",
        "cts",
        SKY,
    ),
    (
        Tool::Module(Module::Routing),
        "布线",
        "Routing",
        "routing",
        SKY,
    ),
    (Tool::Layout, "版图编辑", "Layout Editor", "layout", LILAC),
    (
        Tool::Module(Module::Timing),
        "时序分析",
        "Timing · STA",
        "timing",
        LILAC,
    ),
    (
        Tool::Verify,
        "验证管理器",
        "DRC / LVS / ERC",
        "verify",
        LILAC,
    ),
    (Tool::Pdk, "工艺库", "PDK Manager", "pdk", GOLD),
    (Tool::Agent, "Agent 中心", "Agent Workflow", "agent", ACCENT),
    (Tool::Review, "人工复核", "Human Review", "review", GOLD),
];

pub(super) fn named(name: &str) -> Option<Tool> {
    match name {
        "db" => Some(Tool::Db),
        "closure" => Some(Tool::Closure),
        "assistant" => Some(Tool::Assistant),
        "netlist" => Some(Tool::Netlist),
        "row" => Some(Tool::Row),
        "rtl-flow" => Some(Tool::RtlFlow),
        "flow" => Some(Tool::Flow),
        _ => TOOLS.iter().find(|item| item.3 == name).map(|item| item.0),
    }
}
fn primary(label: &str) -> Button<'_> {
    Button::new(RichText::new(label).strong().color(NAVY))
        .fill(ACCENT)
        .corner_radius(6)
}
fn label(ui: &Ui, at: egui::Pos2, text: &str, size: f32, color: Color32) {
    ui.painter().text(
        at,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size),
        color,
    );
}
fn tile(ui: &mut Ui, tool: Tool, title: &str, sub: &str, col: Color32, size: egui::Vec2) -> bool {
    let col = crate::theme::color(ui, col);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = resp.hovered() || resp.has_focus();
    let p = ui.painter();
    p.rect(
        r,
        10,
        if hover {
            crate::theme::color(ui, Color32::from_rgb(32, 48, 66))
        } else {
            crate::theme::color(ui, CARD)
        },
        Stroke::new(
            1.0_f32,
            if hover {
                col
            } else {
                crate::theme::color(ui, BORDER)
            },
        ),
        StrokeKind::Inside,
    );
    let start = r.left_center();
    let icon = start + vec2(if size.x < 198. { 25. } else { 34. }, 0.);
    p.rect_filled(
        egui::Rect::from_center_size(icon, vec2(38., 38.)),
        9,
        col.gamma_multiply(0.11),
    );
    icons::draw(p, icon, tool, col);
    label(
        ui,
        icon + vec2(30., -11.),
        title,
        16.,
        crate::theme::color(ui, TEXT),
    );
    label(
        ui,
        icon + vec2(30., 12.),
        sub,
        13.,
        crate::theme::color(ui, MUTED),
    );
    if hover {
        p.text(
            r.right_top() + vec2(-11., 10.),
            Align2::RIGHT_TOP,
            "↗",
            FontId::proportional(15.),
            col,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
fn count(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else {
        format!("{},{:03}", count(n / 1000), n % 1000)
    }
}
fn project_info(project: &Project, after: Option<&str>) -> (String, Color32) {
    let Some(n) = project.drc else {
        return (
            if project.db.is_some() {
                "Design DB"
            } else if project.gds.is_some() {
                "GDSII"
            } else {
                "RTL Project"
            }
            .into(),
            SKY,
        );
    };
    let mut info = format!(
        "DRC {}  ·  LVS {}",
        count(n),
        match project.lvs.as_deref() {
            Some("PASS" | "CORRECT") => "通过",
            Some("NOT_RUN") | None => "未运行",
            Some(s) => s,
        }
    );
    if let Some(n) = project.erc {
        info.push_str(&format!("  ·  ERC {}", count(n)));
    } else if project.db.is_some() {
        info.push_str("  ·  ERC 待查");
    }
    if let Some(status) = after {
        info.push_str(match status {
            "PASS" => "  ·  填充后 STA 通过",
            "INCONCLUSIVE" => "  ·  填充后 STA 待确认",
            "FAIL" => "  ·  填充后 STA 未通过",
            "证据不符" => "  ·  填充后证据不符",
            _ => "  ·  填充后 STA 未提取",
        });
    } else if let Some(status) = &project.sta {
        info.push_str(match status.as_str() {
            "PASS" => "  ·  填充前 STA 通过",
            "INCONCLUSIVE" => "  ·  填充前 STA 待确认",
            _ => "  ·  填充前 STA 待查",
        });
    }
    let ok = n == 0
        && matches!(project.lvs.as_deref(), Some("PASS" | "CORRECT"))
        && project.erc == Some(0)
        && project.sta.as_deref() == Some("PASS")
        && after == Some("PASS");
    (info, if ok { ACCENT } else { GOLD })
}
#[cfg(test)]
#[test]
fn recent_color_requires_erc_evidence() {
    let mut project = Project {
        db: Some("db".into()),
        drc: Some(0),
        lvs: Some("PASS".into()),
        sta: Some("PASS".into()),
        ..Default::default()
    };
    assert_eq!(project_info(&project, None).1, GOLD);
    project.erc = Some(9);
    let (label, color) = project_info(&project, None);
    assert_eq!(color, GOLD);
    assert!(label.contains("ERC 9"));
    project.erc = Some(0);
    assert_eq!(project_info(&project, None).1, GOLD);
    assert_eq!(project_info(&project, Some("INCONCLUSIVE")).1, GOLD);
    assert_eq!(project_info(&project, Some("PASS")).1, ACCENT);
}
fn heading(ui: &mut Ui, title: &str, description: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .size(18.)
                .strong()
                .color(crate::theme::color(ui, TEXT)),
        );
        ui.add_space(3.);
        ui.colored_label(crate::theme::color(ui, MUTED), description);
    });
}
impl Studio {
    fn header(&self, ctx: &Context, cmd: &mut Option<Command>) {
        egui::TopBottomPanel::top("studio.header")
            .frame(
                Frame::NONE
                    .fill(self.appearance.tone(CARD))
                    .inner_margin(egui::Margin::symmetric(24, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(36.);
                    let (r, response) = ui.allocate_exact_size(vec2(34., 34.), Sense::click());
                    icons::mark(ui.painter(), r.center());
                    if response.on_hover_text("返回工作台").clicked() {
                        *cmd = Some(Command::Home);
                    }
                    ui.add_space(2.);
                    ui.label(
                        RichText::new("SiliconForge")
                            .color(self.appearance.tone(TEXT))
                            .strong()
                            .size(22.),
                    );
                    ui.label(
                        RichText::new("Studio")
                            .color(self.appearance.tone(ACCENT))
                            .size(22.),
                    );
                    ui.label(
                        RichText::new(concat!(" v", env!("CARGO_PKG_VERSION")))
                            .color(self.appearance.tone(MUTED))
                            .size(12.),
                    );
                    if self.screen != Screen::Home {
                        ui.add_space(12.);
                        if ui.button("← 工作台").clicked() {
                            *cmd = Some(Command::Home);
                        }
                    }
                    if self.closure.busy() {
                        ui.spinner();
                        if ui.button("候选运行中").clicked() {
                            *cmd = Some(Command::Launch(Tool::Closure));
                        }
                    }
                    if self.tasks.busy() {
                        ui.spinner();
                        if ui.button("运行中").clicked() {
                            *cmd = Some(Command::Launch(Tool::Flow));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button(if self.appearance.dark {
                                "浅色模式"
                            } else {
                                "深色模式"
                            })
                            .on_hover_text("切换主题并记住选择")
                            .clicked()
                        {
                            *cmd = Some(Command::ToggleTheme);
                        }
                        for (s, mode) in [("Agent 模式", true), ("工程师模式", false)] {
                            let active = mode == self.agent;
                            let b = Button::new(RichText::new(s).color(if active {
                                self.appearance.tone(ACCENT)
                            } else {
                                self.appearance.tone(MUTED)
                            }))
                            .min_size(vec2(105., 32.))
                            .corner_radius(6)
                            .fill(if active {
                                self.appearance.tone(Color32::from_rgb(23, 64, 68))
                            } else {
                                self.appearance.tone(NAVY)
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active {
                                    self.appearance.tone(ACCENT)
                                } else {
                                    self.appearance.tone(BORDER)
                                },
                            ));
                            if ui.add(b).clicked() {
                                *cmd = Some(Command::Mode(mode));
                            }
                        }
                        if (self.app.source_path.is_some() || self.app.dirty)
                            && ui
                                .button(if self.app.dirty {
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
            });
    }
    fn home(&self, ui: &mut Ui, cmd: &mut Option<Command>) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("工作台")
                    .size(26.)
                    .color(self.appearance.tone(TEXT))
                    .strong(),
            );
            ui.add_space(10.);
            if let Some(item) = &self.active {
                ui.colored_label(self.appearance.tone(MUTED), "当前工程");
                ui.add(
                    egui::Label::new(
                        RichText::new(&item.title)
                            .color(self.appearance.tone(ACCENT))
                            .size(16.),
                    )
                    .truncate(),
                );
            } else {
                ui.colored_label(
                    self.appearance.tone(MUTED),
                    "选择最近工程，或从设计工具开始",
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(primary("＋ 打开工程"))
                    .on_hover_text("选择 RTL 工程 project.json 或 GDS 版图")
                    .clicked()
                {
                    *cmd = Some(Command::Pick);
                }
                if ui.button("打开数据库").clicked() {
                    *cmd = Some(Command::BrowseDb);
                }
                if ui.button("示例工程").clicked() {
                    *cmd = Some(Command::Sample);
                }
            });
        });
        ui.add_space(18.);
        let space = ui.available_width();
        let side = (space * 0.32).clamp(294., 415.);
        let left = space - side - 26.;
        let h = ((ui.available_height() - 144.) / 4.).clamp(74., 112.);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(left, 0.), Layout::top_down(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    heading(ui, "设计工具", "Design tools");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                Button::new(
                                    RichText::new(if self.agent {
                                        "自动流程  →"
                                    } else {
                                        "分步运行  →"
                                    })
                                    .color(self.appearance.tone(ACCENT)),
                                )
                                .fill(self.appearance.tone(Color32::from_rgb(22, 62, 66))),
                            )
                            .clicked()
                        {
                            *cmd = Some(Command::Launch(Tool::Flow));
                        }
                    });
                });
                ui.add_space(4.);
                ui.spacing_mut().item_spacing = vec2(10., 10.);
                let w = (left - 20.) / 3.;
                for row in TOOLS.chunks(3) {
                    ui.horizontal(|ui| {
                        for &(t, title, sub, _, col) in row {
                            if tile(ui, t, title, sub, col, vec2(w, h)) {
                                *cmd = Some(Command::Launch(t));
                            }
                        }
                    });
                }
                ui.add_space(1.);
                ui.horizontal_wrapped(|ui| {
                    for (title, t) in [
                        ("自动修复与收敛", Tool::Closure),
                        ("设计数据库", Tool::Db),
                        ("网表实现", Tool::Netlist),
                        ("单元行", Tool::Row),
                        ("RTL 验证流程", Tool::RtlFlow),
                        ("AI 讨论", Tool::Assistant),
                    ] {
                        if ui.button(title).clicked() {
                            *cmd = Some(Command::Launch(t));
                        }
                    }
                });
            });
            ui.add_space(14.);
            ui.allocate_ui_with_layout(vec2(side, 0.), Layout::top_down(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(30.);
                    heading(ui, "最近工程", "上次记录");
                });
                ui.add_space(4.);
                if self.catalog.items.is_empty() {
                    ui.colored_label(
                        self.appearance.tone(MUTED),
                        "打开工程后，记录会显示在这里。",
                    );
                    if ui.button("打开示例工程").clicked() {
                        *cmd = Some(Command::Sample);
                    }
                }
                for (i, item) in self.catalog.items.iter().enumerate() {
                    let current = self.active.as_ref().is_some_and(|a| a.id == item.id);
                    let (r, _) =
                        ui.allocate_exact_size(vec2(side, (h * 4. + 6.) / 5.), Sense::hover());
                    let split = r.right() - 68.;
                    let select = ui.interact(
                        r.with_max_x(split),
                        ui.id().with(("select", i)),
                        Sense::click(),
                    );
                    let open = ui.interact(
                        r.with_min_x(split),
                        ui.id().with(("open", i)),
                        Sense::click(),
                    );
                    let hovered = select.hovered() || open.hovered();
                    ui.painter().rect(
                        r,
                        9,
                        if current {
                            self.appearance.tone(Color32::from_rgb(21, 53, 61))
                        } else {
                            self.appearance.tone(CARD)
                        },
                        Stroke::new(
                            1.0_f32,
                            if current || hovered {
                                self.appearance.tone(ACCENT)
                            } else {
                                self.appearance.tone(BORDER)
                            },
                        ),
                        StrokeKind::Inside,
                    );
                    let start = r.left_center() + vec2(14., 0.);
                    let (info, color) = project_info(item, self.verification.sta_state(item));
                    let color = self.appearance.tone(color);
                    let text = ui
                        .painter()
                        .with_clip_rect(r.with_max_x(split - 3.).intersect(ui.clip_rect()));
                    text.text(
                        start - vec2(0., 21.),
                        Align2::LEFT_CENTER,
                        &item.title,
                        FontId::proportional(16.),
                        self.appearance.tone(TEXT),
                    );
                    text.text(
                        start,
                        Align2::LEFT_CENTER,
                        &item.subtitle,
                        FontId::proportional(12.5),
                        self.appearance.tone(MUTED),
                    );
                    // The open target occupies the upper half of the row.
                    let summary = ui
                        .painter()
                        .with_clip_rect(r.shrink(3.).intersect(ui.clip_rect()));
                    summary.text(
                        start + vec2(0., 21.),
                        Align2::LEFT_CENTER,
                        &info,
                        FontId::proportional(12.),
                        color,
                    );
                    label(
                        ui,
                        egui::pos2(split + 4., r.center().y - 6.),
                        "打开 →",
                        14.,
                        self.appearance.tone(ACCENT),
                    );
                    if select
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!(
                            "选择 {}，再点击左侧工具\n上次记录  {info}",
                            item.title
                        ))
                        .clicked()
                    {
                        *cmd = Some(Command::Recent(i, false));
                    }
                    if open
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if item.db.is_some() {
                            "打开设计数据库"
                        } else {
                            "打开工程"
                        })
                        .clicked()
                    {
                        *cmd = Some(Command::Recent(i, true));
                    }
                }
                ui.add_space(5.);
                ui.colored_label(
                    self.appearance.tone(MUTED),
                    "点击工程名选择工程，点击「打开」进入设计。",
                );
            });
        });
    }
    fn page(&mut self, ui: &mut Ui, cmd: &mut Option<Command>) {
        ui.horizontal_wrapped(|ui| {
            let title = self
                .active
                .as_ref()
                .map(|p| p.title.as_str())
                .unwrap_or("未选择工程");
            ui.label(
                RichText::new(title)
                    .size(18.)
                    .strong()
                    .color(self.appearance.tone(ACCENT)),
            );
            ui.separator();
            for &(t, text, _, _, _) in &TOOLS {
                if let Tool::Module(m) = t
                    && ui
                        .selectable_label(self.screen == Screen::Module(m), text)
                        .clicked()
                {
                    *cmd = Some(Command::Launch(t));
                }
            }
            for (t, name, page) in [
                (Tool::Verify, "验证管理器", Screen::Verify),
                (Tool::Closure, "自动修复", Screen::Closure),
                (Tool::Flow, "运行流程", Screen::Flow),
            ] {
                if ui.selectable_label(self.screen == page, name).clicked() {
                    *cmd = Some(Command::Launch(t));
                }
            }
            if ui.button("打开工程…").clicked() {
                *cmd = Some(Command::Pick);
            }
        });
        ui.separator();
        ui.add_space(6.);
        match self.screen {
            Screen::Module(m) => {
                let project = self.active.as_ref().and_then(|p| p.project.as_deref());
                let db = self.active.as_ref().and_then(|p| p.db.as_deref());
                if let Some(action) = self.workspace.show(ui, m, project, db) {
                    use workspaces::Action::*;
                    *cmd = Some(match action {
                        Project(p) => Command::Project(p),
                        OpenDb => Command::Launch(Tool::Db),
                        OpenLayout => Command::Launch(Tool::Layout),
                        Run => Command::Launch(Tool::Flow),
                        Trace(id) => Command::Trace(id),
                    });
                }
            }
            Screen::Flow => {
                ScrollArea::vertical().id_salt("automation").show(ui, |ui| {
                    heading(
                        ui,
                        if self.agent {
                            "Agent 中心"
                        } else {
                            "分步运行"
                        },
                        "RTL → GDS",
                    );
                    ui.add_space(6.);
                    if self.active.is_some() && self.project().is_none() && self.db().is_none() {
                        ui.colored_label(
                            self.appearance.tone(GOLD),
                            "当前工程只有版图。请进入物理验证，或选择 RTL 工程后执行数字流程。",
                        );
                        ui.horizontal(|ui| {
                            for (name, action) in [
                                ("物理验证", Command::Launch(Tool::Verify)),
                                ("打开 RTL 工程", Command::Pick),
                                ("载入示例", Command::Sample),
                            ] {
                                if ui.button(name).clicked() {
                                    *cmd = Some(action);
                                }
                            }
                        });
                        return;
                    }
                    let project = self.active.as_ref().and_then(|p| p.project.as_deref());
                    let db = self.active.as_ref().and_then(|p| p.db.as_deref());
                    if let Some(action) = self.tasks.show(ui, project, db, self.agent) {
                        use automation::Action::*;
                        *cmd = Some(match action {
                            Project(p) => Command::Project(p),
                            Result { db, gds } => Command::Output(db, Some(gds)),
                            Verify(db) => Command::VerifyOutput(db),
                            OpenRtlFlow => Command::Launch(Tool::RtlFlow),
                            OpenReview => Command::Launch(Tool::Review),
                            OpenDb(db) => Command::Output(db, None),
                        });
                    }
                });
            }
            Screen::Verify => {
                ScrollArea::vertical().id_salt("physical").show(ui, |ui| {
                    if self.remote.show(ui, &self.host, &mut self.watch) {
                        self.verification.reload();
                    }
                    if let Some(c) = self.verification.show(
                        ui,
                        self.active.as_ref(),
                        &self.catalog.items,
                        &self.watch,
                    ) {
                        *cmd = Some(c);
                    }
                });
            }
            Screen::Closure => {
                ScrollArea::vertical().id_salt("closure").show(ui, |ui| {
                    if let Some(c) = self
                        .closure
                        .show(ui, self.active.as_ref(), self.tasks.busy())
                    {
                        *cmd = Some(c);
                    }
                });
            }
            _ => {}
        }
    }
    pub(super) fn show(&mut self, ctx: &Context) {
        let mut cmd = None;
        self.header(ctx, &mut cmd);
        egui::TopBottomPanel::bottom("studio.status").frame(Frame::NONE.fill(self.appearance.tone(CARD)).inner_margin(egui::Margin::symmetric(24,7))).show(ctx,|ui|{
            ui.horizontal(|ui|{
                ui.colored_label(self.appearance.tone(ACCENT),"●");
                ui.colored_label(self.appearance.tone(MUTED),if self.tasks.busy(){"本地任务运行中"}else{"本地工作区"});
                ui.separator();
                ui.colored_label(self.appearance.tone(MUTED),"RTL    /    Synthesis    /    Place & Route    /    GDS    /    Verification");
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{ui.colored_label(self.appearance.tone(MUTED),"发布前需人工复核");});
            });
        });
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(self.appearance.tone(NAVY))
                    .inner_margin(egui::Margin::symmetric(26, 20)),
            )
            .show(ctx, |ui| {
                if !self.message.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("关闭").clicked() {
                            cmd = Some(Command::Clear);
                        }
                        ui.colored_label(self.appearance.tone(GOLD), &self.message);
                    });
                    ui.add_space(5.);
                }
                if self.screen == Screen::Home {
                    ScrollArea::vertical()
                        .id_salt("studio.home")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.home(ui, &mut cmd));
                } else {
                    self.page(ui, &mut cmd);
                }
            });
        if let Some(job) = &self.loading {
            egui::Modal::new("reading.gds".into()).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在校验并加载版图…");
                });
                ui.colored_label(
                    self.appearance.tone(MUTED),
                    job.path.file_name().unwrap_or_default().to_string_lossy(),
                );
            });
        }
        if let Some(action) = cmd {
            if matches!(action, Command::ToggleTheme) {
                if let Err(e) = self.appearance.toggle(ctx) {
                    self.message = format!("本次已切换主题，未能保存偏好 · {e}");
                }
            } else {
                self.command(action);
            }
            ctx.request_repaint();
        }
    }
}
