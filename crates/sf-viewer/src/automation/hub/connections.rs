//! Explicit connections. Only paths are prefilled. A live session owns its
//! credential and any managed model process, independently of the draft UI.
use super::super::{egui, field_name, theme};
use sf_ai::connection::{Endpoint, LocalServer};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

type Reply<T> = Result<(T, String), String>;

struct Link<T> {
    live: Option<T>,
    pending: Option<Receiver<Reply<T>>>,
    closing: Option<std::thread::JoinHandle<()>>,
    message: String,
    generation: u64,
}

impl<T> Default for Link<T> {
    fn default() -> Self {
        Self {
            live: None,
            pending: None,
            closing: None,
            message: String::new(),
            generation: 0,
        }
    }
}

impl<T: Send + 'static> Link<T> {
    fn busy(&self) -> bool {
        self.pending.is_some() || self.closing.is_some()
    }

    fn start(&mut self, ui: &egui::Ui, task: impl FnOnce() -> Reply<T> + Send + 'static) {
        if self.busy() || self.live.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ui.ctx().clone();
        self.generation += 1;
        self.message.clear();
        match std::thread::Builder::new()
            .name("studio-connect".into())
            .spawn(move || {
                let _ = tx.send(task());
                ctx.request_repaint();
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(_) => self.message = "无法创建连接线程".into(),
        }
    }

    fn poll(&mut self) {
        if self.closing.as_ref().is_some_and(|job| job.is_finished()) {
            self.closing = None;
            self.generation += 1;
        }
        let Some(rx) = &self.pending else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("连接线程意外退出".into()),
        };
        self.pending = None;
        self.generation += 1;
        match result {
            Ok((value, text)) => {
                self.live = Some(value);
                self.message = text;
            }
            Err(error) => self.message = error,
        }
    }

    fn heading(&mut self, ui: &mut egui::Ui, title: &str, caption: &str, blocked: bool) -> bool {
        let palette = theme::palette(ui);
        ui.horizontal_wrapped(|ui| {
            ui.strong(title);
            ui.colored_label(palette.muted, caption);
            ui.separator();
            if self.busy() {
                ui.spinner();
                ui.colored_label(
                    theme::palette(ui).warn,
                    if self.closing.is_some() {
                        "正在断开…"
                    } else {
                        "连接测试中…"
                    },
                );
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            } else if self.live.is_some() {
                ui.colored_label(
                    theme::palette(ui).good,
                    format!("已连接  ·  {}", self.message),
                );
                if ui
                    .add_enabled(!blocked, egui::Button::new("断开"))
                    .clicked()
                {
                    self.generation += 1;
                    self.message.clear();
                    if let Some(value) = self.live.take() {
                        // Waiting for a managed inference process to exit belongs off the UI thread.
                        let ctx = ui.ctx().clone();
                        self.closing = std::thread::Builder::new()
                            .name("studio-disconnect".into())
                            .spawn(move || {
                                drop(value);
                                ctx.request_repaint();
                            })
                            .ok();
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                    }
                }
            } else if self.message.is_empty() {
                ui.colored_label(palette.muted, "未连接");
            } else {
                ui.colored_label(theme::palette(ui).bad, &self.message);
            }
        });
        self.live.is_none() && !self.busy()
    }
}

struct Reviewer {
    model: Endpoint,
    _server: Option<LocalServer>,
}

#[derive(Default)]
struct Paths {
    codex: String,
    server: String,
    weights: String,
}

impl Paths {
    fn load() -> Option<Self> {
        let path = std::env::current_exe()
            .ok()?
            .parent()?
            .join("studio-local.json");
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 65536 {
            return None;
        }
        let raw = fs::read(path).ok()?;
        let value: serde_json::Value =
            serde_json::from_slice(raw.strip_prefix(&[239, 187, 191]).unwrap_or(&raw)).ok()?;
        let field = |key: &str| {
            value[key]
                .as_str()
                .filter(|s| {
                    s.len() <= 4096
                        && Path::new(s).is_absolute()
                        && !s.chars().any(char::is_control)
                })
                .unwrap_or_default()
                .to_owned()
        };
        Some(Self {
            codex: field("codex"),
            server: field("server"),
            weights: field("weights"),
        })
    }
}

pub(super) struct Connections {
    paths: Paths,
    managed: bool,
    local: Endpoint,
    remote: Endpoint,
    codex: Link<PathBuf>,
    qwen: Link<Reviewer>,
    api: Link<Endpoint>,
    key_revision: u64,
}

impl Default for Connections {
    fn default() -> Self {
        let paths = Paths::load().unwrap_or_default();
        Self {
            managed: !paths.server.is_empty() && !paths.weights.is_empty(),
            paths,
            local: Endpoint {
                url: "http://127.0.0.1:8081/v1/chat/completions".into(),
                model: "Qwen3.5-4B".into(),
                key: String::new(),
            },
            remote: Endpoint {
                url: "https://api.openai.com/v1/chat/completions".into(),
                ..Default::default()
            },
            codex: Default::default(),
            qwen: Default::default(),
            api: Default::default(),
            key_revision: 0,
        }
    }
}

fn file_field(ui: &mut egui::Ui, name: &str, item: &mut String) {
    ui.horizontal_wrapped(|ui| {
        field_name(ui, name);
        let w = (ui.available_size_before_wrap().x - 100.).clamp(100., 800.);
        ui.add(
            egui::TextEdit::singleline(item)
                .desired_width(w)
                .hint_text("本机绝对路径"),
        );
        if ui.button("选择…").clicked()
            && let Some(p) = rfd::FileDialog::new().set_title(name).pick_file()
        {
            *item = p.to_string_lossy().into_owned();
        }
    });
}

fn endpoint_fields(ui: &mut egui::Ui, endpoint: &mut Endpoint, revision: &mut u64) {
    ui.horizontal_wrapped(|ui| {
        field_name(ui, "服务地址");
        let width = (ui.available_size_before_wrap().x - 20.).clamp(110., 800.);
        if ui
            .add(
                egui::TextEdit::singleline(&mut endpoint.url)
                    .desired_width(width)
                    .hint_text("完整的 /v1/chat/completions 地址"),
            )
            .changed()
        {
            endpoint.key.clear();
            *revision += 1;
        }
    });
    ui.horizontal_wrapped(|ui| {
        field_name(ui, "模型名");
        let w = (ui.available_size_before_wrap().x * 0.36).clamp(90., 320.);
        ui.add(
            egui::TextEdit::singleline(&mut endpoint.model)
                .desired_width(w)
                .hint_text("服务端模型 ID"),
        );
        ui.label("API Key");
        let w = (ui.available_size_before_wrap().x - 20.).clamp(90., 360.);
        // Mask the widget and discard egui's separate plaintext undo history.
        egui::TextEdit::singleline(&mut endpoint.key)
            .id_salt(("session-key", *revision))
            .password(true)
            .desired_width(w)
            .hint_text("仅本次连接使用")
            .show(ui)
            .state
            .clear_undoer();
    });
}

impl Connections {
    pub(super) fn codex(&self) -> Option<PathBuf> {
        self.codex.live.clone()
    }
    pub(super) fn qwen(&self) -> Option<Endpoint> {
        self.qwen.live.as_ref().map(|q| q.model.clone())
    }
    // Only the lifetime-owned process can be used for local chat. Reviewer
    // URLs, even those entered as loopback addresses, are never a fallback.
    pub(super) fn chat_model(&self) -> Option<Endpoint> {
        self.qwen
            .live
            .as_ref()?
            ._server
            .as_ref()
            .map(LocalServer::endpoint)
    }
    pub(super) fn api(&self) -> Option<Endpoint> {
        self.api.live.clone()
    }
    pub(super) fn local_decisions(&self) -> bool {
        self.codex.live.is_some() && self.qwen.live.as_ref().is_some_and(|q| q._server.is_some())
    }
    pub(super) fn generation(&self) -> u64 {
        self.codex.generation + self.qwen.generation + self.api.generation
    }
    pub(super) fn busy(&self) -> bool {
        self.codex.busy() || self.qwen.busy() || self.api.busy()
    }
    pub(super) fn poll(&mut self) {
        self.codex.poll();
        self.qwen.poll();
        self.api.poll();
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, blocked: bool) {
        ui.colored_label(
            theme::palette(ui).muted,
            "已连接的服务会参与新任务。未连接 Codex 时使用原生主控。更换配置前请先断开。",
        );
        if blocked && !self.busy() {
            ui.colored_label(theme::palette(ui).warn, "任务运行期间连接配置已锁定。");
        }
        ui.add_space(4.);
        ui.separator();
        ui.push_id("controller", |ui| {
            ui.set_min_width(ui.available_width());
            if self
                .codex
                .heading(ui, "本地 Codex", "主控 · App Server / MCP", blocked)
            {
                ui.add_enabled_ui(!blocked, |ui| {
                    file_field(ui, "Codex", &mut self.paths.codex);
                    ui.horizontal_wrapped(|ui| {
                        field_name(ui, "");
                        if ui.button("测试并连接").clicked() {
                            let path = PathBuf::from(self.paths.codex.trim());
                            self.codex.start(ui, move || {
                                if !path.is_absolute() {
                                    return Err("请先选择本机 Codex 可执行文件".into());
                                }
                                let cli = PathBuf::from(crate::pdk::cli()?.get_program());
                                sf_agent::control::probe(&cli, &path)?;
                                Ok((path, "公开样例 · 4 个只读工具".into()))
                            });
                        }
                        ui.colored_label(
                            theme::palette(ui).muted,
                            "使用公开样例测试，无需登录，不调用云端模型。",
                        );
                    });
                });
            }
        });
        ui.add_space(8.);
        ui.separator();
        ui.push_id("local-reviewer", |ui| {
            ui.set_min_width(ui.available_width());
            if self
                .qwen
                .heading(ui, "本地 Qwen", "计划复核 · 仅数字回环地址", blocked)
            {
                ui.add_enabled_ui(!blocked, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        field_name(ui, "运行方式");
                        let previous = self.managed;
                        ui.selectable_value(&mut self.managed, false, "已有本机服务");
                        ui.selectable_value(&mut self.managed, true, "启动 GGUF 模型");
                        if self.managed != previous {
                            self.local.key.clear();
                            self.key_revision += 1;
                        }
                    });
                    if self.managed {
                        file_field(ui, "llama-server", &mut self.paths.server);
                        file_field(ui, "GGUF", &mut self.paths.weights);
                    }
                    if self.managed {
                        ui.horizontal_wrapped(|ui| {
                            field_name(ui, "本机推理");
                            ui.colored_label(
                                theme::palette(ui).muted,
                                "Qwen3.5-4B · 连接 Codex 后自动启用逐阶段决策",
                            );
                        });
                    } else {
                        endpoint_fields(ui, &mut self.local, &mut self.key_revision);
                    }
                    ui.horizontal_wrapped(|ui| {
                        field_name(ui, "");
                        if ui
                            .button(if self.managed {
                                "启动并测试"
                            } else {
                                "测试并连接"
                            })
                            .clicked()
                        {
                            let options = self.managed.then(|| {
                                (
                                    PathBuf::from(self.paths.server.trim()),
                                    PathBuf::from(self.paths.weights.trim()),
                                )
                            });
                            let mut model = self.local.clone();
                            self.local.key.clear();
                            self.key_revision += 1;
                            self.qwen.start(ui, move || {
                                let server = if let Some((exe, gguf)) = options {
                                    let instance = LocalServer::start(&exe, &gguf, "Qwen3.5-4B")?;
                                    model = instance.endpoint();
                                    Some(instance)
                                } else {
                                    None
                                };
                                if !model.is_local() {
                                    return Err(
                                        "请使用 127.0.0.1 或 [::1] 的完整本机接口并填写模型名"
                                            .into(),
                                    );
                                }
                                model.test()?;
                                let label = model.model.clone();
                                Ok((
                                    Reviewer {
                                        model,
                                        _server: server,
                                    },
                                    label,
                                ))
                            });
                        }
                        ui.colored_label(
                            theme::palette(ui).muted,
                            "只使用可信程序和模型。测试仅发固定短问题。",
                        );
                    });
                });
            }
        });
        ui.add_space(8.);
        ui.separator();
        ui.push_id("api-reviewer", |ui| {
            ui.set_min_width(ui.available_width());
            if self
                .api
                .heading(ui, "模型 API", "计划复核 · OpenAI 或兼容服务", blocked)
            {
                ui.add_enabled_ui(!blocked, |ui| {
                    endpoint_fields(ui, &mut self.remote, &mut self.key_revision);
                    ui.horizontal_wrapped(|ui| {
                        field_name(ui, "测试请求");
                        ui.colored_label(
                            theme::palette(ui).warn,
                            "只发送 “Reply with the single word OK.”，可能计费。",
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        field_name(ui, "");
                        if ui.button("授权一次测试并连接").clicked() {
                            let model = self.remote.clone();
                            self.remote.key.clear();
                            self.key_revision += 1;
                            self.api.start(ui, move || {
                                model.test()?;
                                let label = model.model.clone();
                                Ok((model, label))
                            });
                        }
                        ui.colored_label(
                            theme::palette(ui).muted,
                            "密钥仅限本次连接。任务复核需另行授权。",
                        );
                    });
                });
            }
        });
    }
}

#[test]
fn chat_never_uses_a_reviewer_as_a_managed_model() {
    let mut links = Connections::default();
    links.api.live = Some(links.remote.clone());
    links.qwen.live = Some(Reviewer {
        model: links.local.clone(),
        _server: None,
    });
    assert!(links.qwen().unwrap().is_local());
    assert!(links.chat_model().is_none());
}

#[cfg(test)]
impl super::Hub {
    pub(in crate::automation) fn team_fixture(&mut self) {
        self.links.paths = Paths {
            codex: std::env::var("SF_LOCAL_CODEX").unwrap(),
            server: std::env::var("SF_LOCAL_SERVER").unwrap(),
            weights: std::env::var("SF_LOCAL_GGUF").unwrap(),
        };
        self.links.managed = true;
    }
}
