use super::{ACCENT, MUTED, theme};
use eframe::egui::{self, Color32, Context, RichText, Ui};
use serde_json::Value;
use sf_ai::{Config, Mode};
use sf_core::CellId;
use sf_gds::Document;
use std::{path::Path, sync::mpsc};

pub fn fonts(ctx: &Context) {
    let windows = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let candidates = [
        windows.join("Fonts/msyh.ttc"),
        windows.join("Fonts/simhei.ttf"),
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".into(),
    ];
    if let Some(data) = candidates.iter().find_map(|p| std::fs::read(p).ok()) {
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("cjk".into(), egui::FontData::from_owned(data).into());
        for family in fonts.families.values_mut() {
            family.push("cjk".into());
        }
        // Use the system's hinted Latin family and code font when available.
        for (file, key, family) in [
            ("segoeui.ttf", "system-ui", egui::FontFamily::Proportional),
            ("consola.ttf", "system-code", egui::FontFamily::Monospace),
        ] {
            if let Ok(bytes) = std::fs::read(windows.join("Fonts").join(file)) {
                fonts
                    .font_data
                    .insert(key.into(), egui::FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, key.into());
            }
        }
        ctx.set_fonts(fonts);
    }
}

type Reply = Result<Value, String>;
#[derive(Default)]
pub struct Assistant {
    pub open: bool,
    profile: Option<Config>,
    name: String,
    mode: Mode,
    alias: String,
    include: bool,
    remote: bool,
    prompt: String,
    question: String,
    pending: Option<mpsc::Receiver<Reply>>,
    result: Option<Reply>,
}
impl Assistant {
    pub fn fresh(&self) -> Self {
        Self {
            open: self.open,
            profile: self.profile.clone(),
            name: self.name.clone(),
            mode: self.mode,
            alias: self.alias.clone(),
            ..Self::default()
        }
    }
    pub fn load(&mut self, path: &Path) {
        self.configure(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref(),
            Config::load(path),
        );
    }
    fn configure(&mut self, name: &str, profile: Result<Config, String>) {
        *self = Self {
            open: true,
            prompt: std::mem::take(&mut self.prompt),
            ..Self::default()
        };
        match profile {
            Ok(c) => {
                self.name = name.into();
                self.alias = c.default_id().into();
                self.profile = Some(c);
            }
            Err(e) => self.result = Some(Err(e)),
        }
    }
    pub(super) fn tick(&mut self) {
        if let Some(rx) = &self.pending {
            let reply = match rx.try_recv() {
                Ok(r) => Some(r),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Err("Assistant stopped".into())),
            };
            if let Some(r) = reply {
                self.result = Some(r);
                self.pending = None;
            }
        }
    }
    pub fn show(&mut self, ctx: &Context, doc: &Document, cell: &CellId) {
        if !self.open {
            return;
        }
        self.tick();
        let surface = if ctx.style().visuals.dark_mode {
            ctx.style().visuals.panel_fill
        } else {
            theme::SHELL_TOP
        };
        egui::SidePanel::right("assistant")
            .default_width(352.)
            .width_range(295.0..=(ctx.available_rect().width() - 300.).clamp(295., 480.))
            .frame(
                egui::Frame::NONE
                    .fill(surface)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let title = ui.heading("AI 讨论");
                    theme::active_line(ui, title.rect.expand2(egui::vec2(0., 3.)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("关闭").clicked() {
                            self.open = false;
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("conversation")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_enabled_ui(self.pending.is_none(), |ui| {
                            self.controls(ui, doc, cell)
                        });
                        if self.pending.is_some() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("正在等待模型回复…");
                            });
                        }
                        if let Some(result) = &self.result {
                            ui.separator();
                            match result {
                                Err(e) => {
                                    ui.colored_label(
                                        crate::theme::color(ui, Color32::LIGHT_RED),
                                        e,
                                    );
                                }
                                Ok(data) => {
                                    ui.strong(&self.question);
                                    if let Some(source) = data["cell_summary"]["cell"].as_str() {
                                        ui.colored_label(
                                            crate::theme::color(ui, MUTED),
                                            format!("发送时的单元快照 · {source}"),
                                        );
                                    }
                                    Self::geometry_panel(ui, &data["geometry_review"]);
                                    if let Some(calls) = data["calls"].as_array() {
                                        if let Some(last) = calls.last() {
                                            ui.colored_label(
                                                crate::theme::color(ui, ACCENT),
                                                format!(
                                                    "{}  ·  调用 {} 次",
                                                    last["id"].as_str().unwrap_or_default(),
                                                    calls.len()
                                                ),
                                            );
                                        }
                                        let answer = data["answer"].as_str().unwrap_or_default();
                                        ui.add(egui::Label::new(answer).selectable(true).wrap());
                                        if ui.button("复制回答").clicked() {
                                            ui.ctx().copy_text(answer.into());
                                        }
                                        ui.separator();
                                        ui.label(
                                            RichText::new("各模型回复")
                                                .small()
                                                .color(crate::theme::color(ui, MUTED)),
                                        );
                                        for (i, call) in calls.iter().enumerate() {
                                            let label = format!(
                                                "{}  ·  {}  ·  {} ms",
                                                call["id"].as_str().unwrap_or_default(),
                                                call["phase"].as_str().unwrap_or_default(),
                                                call["elapsed_ms"]
                                            );
                                            egui::CollapsingHeader::new(label).id_salt(i).show(
                                                ui,
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            call["text"]
                                                                .as_str()
                                                                .unwrap_or_default(),
                                                        )
                                                        .selectable(true)
                                                        .wrap(),
                                                    );
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    });
            });
    }
    fn geometry_panel(ui: &mut Ui, report: &Value) {
        let e = &report["evidence"];
        if e.is_null() {
            return;
        }
        let status = report["status"].as_str().unwrap_or("UNRESOLVED");
        let color = if matches!(status, "MATCHED" | "CORRECTED") {
            crate::theme::color(ui, ACCENT)
        } else {
            crate::theme::color(ui, Color32::LIGHT_YELLOW)
        };
        ui.separator();
        ui.colored_label(color, format!("几何复核 · {status}"));
        if let (Some(w), Some(h), Some(area)) = (
            e["width_um"].as_f64(),
            e["height_um"].as_f64(),
            e["bbox_area_um2"].as_f64(),
        ) {
            ui.strong(format!("包围框  {w:.6} × {h:.6} µm"));
            ui.label(format!("包围框面积  {area:.6} µm²"));
        } else {
            ui.label("无法获取精确尺寸");
        }
        ui.label(format!(
            "矩形数量  本单元 {}  /  含子层级 {}",
            e["local_rectangles"], e["rectangle_occurrences"]
        ));
        if let Some(rounds) = report["rounds"].as_array() {
            for r in rounds {
                if let Some(checks) = r["checks"].as_object() {
                    let values = checks
                        .iter()
                        .map(|(id, v)| format!("{} {}", id, v["status"].as_str().unwrap_or("?")))
                        .collect::<Vec<_>>();
                    ui.small(format!("第 {} 轮 · {}", r["round"], values.join(" / ")));
                    for (id, check) in checks {
                        if let Some(fields) = check["fields"].as_object() {
                            let flagged = fields
                                .iter()
                                .filter_map(|(f, x)| match x.as_str() {
                                    Some("MISMATCH") => Some(format!("{f} 与参考值不符")),
                                    Some("UNSUPPORTED") => Some(format!("{f} 暂不支持")),
                                    Some("MISSING") => Some(format!("{f} 缺失")),
                                    _ => None,
                                })
                                .collect::<Vec<_>>();
                            if !flagged.is_empty() {
                                ui.small(format!("{id} · {}", flagged.join(", ")));
                            }
                        }
                    }
                }
            }
        }
        ui.small(format!(
            "主持模型 · {}",
            report["moderator_check"]["status"].as_str().unwrap_or("?")
        ));
        ui.colored_label(
            crate::theme::color(ui, MUTED),
            "仅复核数值字段 · 未运行 DRC / LVS · 待人工确认",
        );
        ui.separator();
    }
    fn controls(&mut self, ui: &mut Ui, doc: &Document, cell: &CellId) {
        let muted = theme::palette(ui).muted;
        ui.horizontal(|ui| {
            theme::section(ui, "已配置模型");
            theme::count_badge(ui, self.profile.as_ref().map_or(0, |c| c.models().len()))
                .on_hover_text("配置中的模型数量，不代表已连接");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("载入配置…").clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .add_filter("AI 模型配置", &["json"])
                        .pick_file()
                {
                    self.load(&p);
                }
            });
        });
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            if ui.button("OpenAI").clicked() {
                self.configure(
                    "OpenAI",
                    Config::parse(include_bytes!("../../../examples/ai.cloud.json")),
                );
            }
            if ui.button("本地双模型").clicked() {
                self.configure(
                    "本地双模型",
                    Config::parse(include_bytes!("../../../examples/ai.example.json")),
                );
            }
            if ui.button("OpenAI + 本地").clicked() {
                self.configure(
                    "OpenAI + 本地",
                    Config::parse(include_bytes!("../../../examples/ai.openai.json")),
                );
            }
        });
        let Some(config) = &self.profile else {
            ui.add_space(5.);
            ui.label("请选择预设或载入可信的 JSON 配置。点击「提问」后才会请求模型。");
            ui.add_space(5.);
            ui.separator();
            for (title, hint) in [
                (
                    "OpenAI",
                    "两个模型共用 OPENAI_API_KEY。费用和用量限制取决于关联的组织。",
                ),
                (
                    "本地双模型",
                    "小模型 local-small 使用端口 8081，大模型 local-large 使用 8082。单模型可载入 examples/ai.single.json。",
                ),
                (
                    "OpenAI + 本地",
                    "本地模型处理基础问题，复杂问题交给 OpenAI。请先设置 OPENAI_API_KEY。",
                ),
                (
                    "多模型讨论",
                    "选择「讨论」可查看各自的回答、交叉复核意见和主持模型的结论。",
                ),
            ] {
                ui.add_space(8.);
                theme::section(ui, title);
                ui.colored_label(muted, hint);
            }
            return;
        };
        ui.colored_label(crate::theme::color(ui, ACCENT), &self.name);
        ui.horizontal_wrapped(|ui| {
            for mode in Mode::ALL {
                let label = match mode {
                    Mode::Auto => "自动",
                    Mode::Single => "单模型",
                    Mode::Basic => "基础",
                    Mode::Complex => "复杂",
                    Mode::Discuss => "讨论",
                };
                let response = ui.selectable_value(&mut self.mode, mode, label);
                if response.changed() {
                    self.remote = false;
                }
                if self.mode == mode {
                    theme::active_line(ui, response.rect.shrink2(egui::vec2(5., 0.)));
                }
            }
        });
        if self.mode == Mode::Single {
            egui::ComboBox::from_id_salt("single-model")
                .selected_text(&self.alias)
                .show_ui(ui, |ui| {
                    for m in config.models() {
                        if ui
                            .selectable_value(&mut self.alias, m.id.clone(), &m.id)
                            .changed()
                        {
                            self.remote = false;
                        }
                    }
                });
        }
        ui.add(
            egui::TextEdit::multiline(&mut self.prompt)
                .desired_width(f32::INFINITY)
                .desired_rows(4)
                .char_limit(8192)
                .hint_text("输入版图问题…"),
        );
        ui.checkbox(&mut self.include, format!("附带单元摘要 · {}", cell.0))
            .on_hover_text("仅含单元名、单位、数量、包围框和验证状态");
        if self.mode == Mode::Discuss {
            if self.include {
                ui.small("已启用几何复核。首轮后将向复核模型提供重新计算的尺寸和本单元数量。");
            } else {
                ui.small("附带单元摘要后可启用独立几何复核。");
            }
        }
        let alias = (self.mode == Mode::Single).then_some(self.alias.as_str());
        let plan = match config.plan(self.mode, self.prompt.trim(), alias) {
            Ok(p) => p,
            Err(e) => {
                ui.colored_label(crate::theme::color(ui, Color32::LIGHT_RED), e);
                return;
            }
        };
        let total = if plan.moderator.is_some() {
            plan.members.len()
                * (if self.include {
                    config.rounds().max(2)
                } else {
                    config.rounds()
                })
                + 1
        } else {
            1
        };
        ui.colored_label(
            crate::theme::color(ui, MUTED),
            format!("{}  ·  预计请求 {total} 次", plan.reason),
        );
        for m in &plan.members {
            ui.label(RichText::new(format!("{}  ·  {}", m.id, m.model)).strong());
            ui.add(
                egui::Label::new(
                    RichText::new(&m.endpoint)
                        .color(crate::theme::color(ui, MUTED))
                        .small(),
                )
                .wrap(),
            );
        }
        if let Some(m) = plan.moderator {
            ui.label(format!("主持模型  ·  {}", m.id));
            ui.add(
                egui::Label::new(
                    RichText::new(&m.endpoint)
                        .color(crate::theme::color(ui, MUTED))
                        .small(),
                )
                .wrap(),
            );
        }
        if plan.remote() {
            ui.colored_label(
                theme::palette(ui).warn,
                "远程请求可能产生费用。讨论模式会在参与模型间共享回复。请勿发送保密数据。",
            );
            ui.checkbox(&mut self.remote, "仅本次提问允许远程访问");
        } else {
            self.remote = false;
        }
        let ready = !self.prompt.trim().is_empty() && (!plan.remote() || self.remote);
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, theme::primary(ui, "提问")).clicked() {
                let context = if self.include {
                    match sf_ai::CellContext::new(doc, cell) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            self.result = Some(Err(e));
                            return;
                        }
                    }
                } else {
                    None
                };
                let (tx, rx) = mpsc::channel();
                self.pending = Some(rx);
                self.result = None;
                self.question = self.prompt.clone();
                let prompt = self.question.clone();
                let remote = std::mem::take(&mut self.remote);
                let chosen = alias.map(str::to_string);
                let mode = self.mode;
                let c = config.clone();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ =
                        tx.send(c.run_with_cell(mode, &prompt, chosen.as_deref(), context, remote));
                    ctx.request_repaint();
                });
            }
            if ui.button("清空").clicked() {
                self.result = None;
                self.prompt.clear();
                self.remote = false;
                self.question.clear();
            }
        });
        ui.small("回答仅供参考。此处不会修改版图或运行签核检查。");
    }
}
