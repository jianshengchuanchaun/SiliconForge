use super::*;
use crate::{ACCENT, MUTED};
use egui::{
    Align, Align2, Button, Color32, FontId, Frame, Layout, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, vec2,
};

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
pub(crate) fn count(n: u64) -> String {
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
mod chrome;
mod home;
mod inspector;
mod switcher;
use crate::theme::{self, palette};
#[derive(Default)]
pub(super) struct Shell {
    rail: Option<bool>,
    inspector: Option<bool>,
    filter: String,
    scope: usize,
    switcher: switcher::Switcher,
    summary: inspector::Summary,
}

#[cfg(test)]
mod tests;
impl Shell {
    fn can_inspect(&self, width: f32) -> bool {
        width >= if self.rail == Some(true) { 1060. } else { 940. }
    }
}
impl Studio {
    fn page(&mut self, ui: &mut Ui, cmd: &mut Option<Command>) {
        let theme = palette(ui);
        ui.horizontal(|ui| {
            ui.set_height(28.);
            if ui.button("工作台").on_hover_text("返回工作台").clicked() {
                *cmd = Some(Command::Home)
            }
            ui.colored_label(theme.muted, "/");
            let title = self
                .active
                .as_ref()
                .map_or("未选择工程", |p| p.title.as_str());
            ui.add_sized(
                [ui.available_width().min(310.) - 124., 24.],
                egui::Label::new(egui::RichText::new(title).strong()).truncate(),
            )
            .on_hover_text(title);
            let tool = match self.screen {
                Screen::Module(m) => Some(Tool::Module(m)),
                Screen::Verify => Some(Tool::Verify),
                _ => None,
            };
            if let Some((_, name, ..)) = TOOLS.iter().find(|j| Some(j.0) == tool) {
                ui.colored_label(theme.muted, "/");
                ui.label(RichText::new(*name).size(17.).strong().color(theme.text));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("打开工程…").clicked() {
                    *cmd = Some(Command::Pick);
                }
                if self.screen == Screen::Verify
                    && self
                        .active
                        .as_ref()
                        .is_some_and(|p| p.gds.is_some() && (p.db.is_some() || p.project.is_some()))
                    && ui.button("查看版图").clicked()
                {
                    *cmd = Some(Command::Launch(Tool::Layout));
                }
            });
        });
        ui.separator();
        ui.add_space(3.);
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
                        JumpRtl => Command::Launch(Tool::Module(Module::Rtl)),
                        JumpLayout(v) => Command::JumpLayout(v),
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
                    if self.agent && ui.button("返回对话").clicked() {
                        *cmd = Some(Command::Launch(Tool::Agent));
                    }
                    ui.add_space(6.);
                    let action =
                        if self.active.is_some() && self.project().is_none() && self.db().is_none()
                        {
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
                            if self.agent {
                                self.tasks.layout_links(ui)
                            } else {
                                None
                            }
                        } else {
                            let project = self.active.as_ref().and_then(|p| p.project.as_deref());
                            let db = self.active.as_ref().and_then(|p| p.db.as_deref());
                            self.tasks.show(ui, project, db, self.agent)
                        };
                    if let Some(action) = action {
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
                    if let Some(p) = self
                        .active
                        .as_ref()
                        .filter(|p| p.db.is_some() || p.project.is_some())
                    {
                        ui.push_id("unified-checks", |ui| {
                            if let Some(a) = self.workspace.show(
                                ui,
                                Module::Verification,
                                p.project.as_deref(),
                                p.db.as_deref(),
                            ) {
                                use workspaces::Action::*;
                                *cmd = Some(match a {
                                    Project(p) => Command::Project(p),
                                    OpenDb => Command::Launch(Tool::Db),
                                    OpenLayout => Command::Launch(Tool::Layout),
                                    Run => Command::Launch(Tool::Flow),
                                    Trace(id) => Command::Trace(id),
                                    JumpRtl => Command::Launch(Tool::Module(Module::Rtl)),
                                    JumpLayout(v) => Command::JumpLayout(v),
                                });
                            }
                        });
                        ui.separator();
                    }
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
        self.chat_keys(ctx, self.shell.switcher.visible());
        self.chrome(ctx, &mut cmd);
        if self.shell.switcher.visible() {
            // Chrome can open the palette in this very frame, before the
            // background composer is drawn. Let the palette own the input.
            self.chat.blur(ctx);
            self.shell.switcher.claim_input(ctx);
        }
        if self.chat.open {
            self.chat_side(ctx);
        } else {
            self.inspector(ctx, &mut cmd);
        }
        let p = theme::tones(self.appearance.dark);
        let home = self.screen == Screen::Home;
        let light = !self.appearance.dark;
        let edge = if home {
            if light && ctx.available_rect().width() >= 658. {
                12
            } else {
                0
            }
        } else if light {
            18
        } else {
            14
        };
        let mut surface = Frame::NONE
            .fill(p.bg)
            .inner_margin(egui::Margin::symmetric(edge, if home { 0 } else { 8 }));
        if light {
            let body = ctx.available_rect();
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                egui::Rect::from_min_size(body.min, vec2(16., 16.)),
                0,
                theme::SHELL_TOP,
            );
            surface = surface
                .corner_radius(egui::CornerRadius {
                    nw: 14,
                    ..Default::default()
                })
                .stroke(Stroke::new(1.0_f32, p.border));
        }
        egui::CentralPanel::default()
            .frame(surface)
            .show(ctx, |ui| {
                if !self.message.is_empty() {
                    if light && home {
                        ui.add_space(10.);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("关闭").clicked() {
                            cmd = Some(Command::Clear);
                        }
                        ui.colored_label(self.appearance.tone(GOLD), &self.message);
                    });
                    ui.add_space(5.);
                }
                if self.chat_center() {
                    self.chat_main(ui, &mut cmd);
                } else if self.screen == Screen::Home {
                    self.home(ui, &mut cmd);
                } else {
                    self.page(ui, &mut cmd);
                }
            });
        if self.loading.is_none() {
            self.shell.switcher.show(ctx, &self.catalog.items, &mut cmd);
        }
        self.loading_dialog(ctx);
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
        if !self.shell.switcher.visible() {
            self.chat_tick(ctx);
        }
    }
    pub(super) fn loading_dialog(&mut self, ctx: &Context) {
        if let Some(job) = &self.loading {
            let cancel = egui::Modal::new("reading.gds".into())
                .show(ctx, |ui| {
                    ui.set_width((ctx.screen_rect().width() - 56.).clamp(180., 332.));
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在校验并加载版图…");
                    });
                    let name = job.path.file_name().unwrap_or_default().to_string_lossy();
                    ui.add(
                        egui::Label::new(RichText::new(&*name).color(self.appearance.tone(MUTED)))
                            .truncate(),
                    )
                    .on_hover_text(&*name);
                    job.chat.is_some()
                        && ui
                            .button("取消载入")
                            .on_hover_text("忽略后台读取结果，保留当前画布并取消后续步骤")
                            .clicked()
                })
                .inner;
            if cancel {
                self.cancel_chat_load();
                ctx.request_repaint();
            }
        }
    }
}
