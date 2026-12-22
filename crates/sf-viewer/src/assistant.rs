use super::{ACCENT, MUTED};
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
    pub fn show(&mut self, ctx: &Context, doc: &Document, cell: &CellId) {
        if !self.open {
            return;
        }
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
        egui::SidePanel::right("assistant")
            .default_width(352.)
            .width_range(295.0..=480.0)
            .show(ctx, |ui| {
                ui.add_space(5.);
                ui.horizontal(|ui| {
                    ui.heading("AI assistant");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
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
                                ui.label("Waiting for model replies…");
                            });
                        }
                        if let Some(result) = &self.result {
                            ui.separator();
                            match result {
                                Err(e) => {
                                    ui.colored_label(Color32::LIGHT_RED, e);
                                }
                                Ok(data) => {
                                    ui.strong(&self.question);
                                    if let Some(source) = data["cell_summary"]["cell"].as_str() {
                                        ui.colored_label(
                                            MUTED,
                                            format!("Snapshot at send time · {source}"),
                                        );
                                    }
                                    if let Some(calls) = data["calls"].as_array() {
                                        if let Some(last) = calls.last() {
                                            ui.colored_label(
                                                ACCENT,
                                                format!(
                                                    "{}  ·  {} calls",
                                                    last["id"].as_str().unwrap_or_default(),
                                                    calls.len()
                                                ),
                                            );
                                        }
                                        let answer = data["answer"].as_str().unwrap_or_default();
                                        ui.add(egui::Label::new(answer).selectable(true).wrap());
                                        if ui.button("Copy answer").clicked() {
                                            ui.ctx().copy_text(answer.into());
                                        }
                                        ui.separator();
                                        ui.label(
                                            RichText::new("MODEL REPLIES").small().color(MUTED),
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
    fn controls(&mut self, ui: &mut Ui, doc: &Document, cell: &CellId) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Load profile…").clicked()
                && let Some(p) = rfd::FileDialog::new()
                    .add_filter("AI profile", &["json"])
                    .pick_file()
            {
                self.load(&p);
            }
            if ui.button("OpenAI").clicked() {
                self.configure(
                    "OpenAI",
                    Config::parse(include_bytes!("../../../examples/ai.cloud.json")),
                );
            }
            if ui.button("Local pair").clicked() {
                self.configure(
                    "Local pair",
                    Config::parse(include_bytes!("../../../examples/ai.example.json")),
                );
            }
            if ui.button("OpenAI + local").clicked() {
                self.configure(
                    "OpenAI + local",
                    Config::parse(include_bytes!("../../../examples/ai.openai.json")),
                );
            }
        });
        let Some(config) = &self.profile else {
            ui.label("Choose a preset or load a trusted JSON profile. No model is contacted until you press Ask.");
            ui.separator();
            ui.strong("Local pair");
            ui.label("Use local-small on port 8081 and local-large on port 8082. For one server, load examples/ai.single.json.");
            ui.strong("OpenAI");
            ui.label("Use your OPENAI_API_KEY for both models. API credits and usage limits depend on the linked organization.");
            ui.strong("OpenAI + local");
            ui.label(
                "Use your OPENAI_API_KEY for complex tasks. Select Single to use OpenAI alone.",
            );
            ui.strong("Discuss");
            ui.label("Compare independent opinions, review peer feedback and read the moderator’s conclusion.");
            return;
        };
        ui.colored_label(ACCENT, &self.name);
        ui.horizontal_wrapped(|ui| {
            for mode in Mode::ALL {
                if ui
                    .selectable_value(&mut self.mode, mode, mode.label())
                    .changed()
                {
                    self.remote = false;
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
                .hint_text("Ask a question about the layout…"),
        );
        ui.checkbox(
            &mut self.include,
            format!("Include cell summary · {}", cell.0),
        )
        .on_hover_text("Cell name, units, counts, bounds and verification status only");
        let alias = (self.mode == Mode::Single).then_some(self.alias.as_str());
        let plan = match config.plan(self.mode, self.prompt.trim(), alias) {
            Ok(p) => p,
            Err(e) => {
                ui.colored_label(Color32::LIGHT_RED, e);
                return;
            }
        };
        let total = if plan.moderator.is_some() {
            plan.members.len() * config.rounds() + 1
        } else {
            1
        };
        ui.colored_label(MUTED, format!("{}  ·  requests {total}", plan.reason));
        for m in &plan.members {
            ui.label(RichText::new(format!("{}  ·  {}", m.id, m.model)).strong());
            ui.add(egui::Label::new(RichText::new(&m.endpoint).color(MUTED).small()).wrap());
        }
        if let Some(m) = plan.moderator {
            ui.label(format!("Moderator  ·  {}", m.id));
            ui.add(egui::Label::new(RichText::new(&m.endpoint).color(MUTED).small()).wrap());
        }
        if plan.remote() {
            ui.colored_label(Color32::LIGHT_YELLOW,"Remote requests may cost money. In discussion mode, replies are shared with peers.");
            ui.checkbox(&mut self.remote, "Allow remote access for this question");
        } else {
            self.remote = false;
        }
        let ready = !self.prompt.trim().is_empty() && (!plan.remote() || self.remote);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(RichText::new("Ask").color(ACCENT).strong()),
                )
                .clicked()
            {
                let context = if self.include {
                    match sf_ai::summary(doc, cell) {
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
                    let _ = tx.send(c.run(mode, &prompt, chosen.as_deref(), context, remote));
                    ctx.request_repaint();
                });
            }
            if ui.button("Clear").clicked() {
                self.result = None;
                self.prompt.clear();
                self.remote = false;
                self.question.clear();
            }
        });
        ui.small("Advisory only. No changes or signoff checks.");
    }
}
