//! The startup shell owns one editor. Returning home retains its unsaved document.
use crate::{
    App, automation, digital,
    recent::{self, Project},
    workspaces::{self, Module},
};
use eframe::egui::{self, Context};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};
mod catalog;
mod chat;
pub(crate) use chat::chat_button;
mod closure;
mod icons;
mod interface;
pub(crate) use icons::mark;
pub(crate) use interface::count;
mod remote;
#[cfg(test)]
mod tests;
mod verification;

#[derive(Default)]
pub(crate) struct Launch {
    manifest: Option<PathBuf>,
    dark: Option<bool>,
    watch: Vec<PathBuf>,
    tracking: Vec<String>,
    pub(super) direct: bool,
    chat: bool,
    selection: Option<String>,
    tool: Option<String>,
    agent: bool,
    message: String,
    user_store: Option<PathBuf>,
    hold_results: Option<PathBuf>,
    db: Option<PathBuf>,
    project: Option<PathBuf>,
}
impl Launch {
    pub(crate) fn parse(input: impl IntoIterator<Item = OsString>) -> (Self, Vec<OsString>) {
        let mut launch = Self::default();
        let mut legacy = Vec::new();
        let mut args = input.into_iter();
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next().filter(|s| !s.is_empty()).or_else(|| {
                    launch.message = format!("缺少 {} 的参数", arg.to_string_lossy());
                    None
                })
            };
            if arg == "--studio-projects" {
                launch.manifest = value().map(PathBuf::from);
            } else if arg == "--studio-theme" {
                if let Some(v) = value() {
                    launch.dark = match v.to_str() {
                        Some("dark") => Some(true),
                        Some("light") => Some(false),
                        _ => {
                            launch.message = "主题需为 light 或 dark".into();
                            None
                        }
                    };
                }
            } else if arg == "--studio-track" {
                if let Some(v) = value() {
                    launch.tracking.push(v.to_string_lossy().into_owned());
                }
            } else if arg == "--studio-watch" {
                if let Some(v) = value() {
                    launch.watch.push(v.into());
                }
            } else if arg == "--studio-select" {
                launch.selection = value().map(|p| p.to_string_lossy().to_string());
            } else if arg == "--studio-module" {
                launch.tool = value().map(|p| p.to_string_lossy().to_string());
            } else if arg == "--studio-chat" {
                launch.chat = true;
            } else if arg == "--studio-agent" {
                launch.agent = true;
            } else if arg == "--studio-hold-results" {
                launch.hold_results = value().map(PathBuf::from);
            } else if arg == "--studio-store" {
                launch.user_store = value().map(PathBuf::from);
            } else if arg == "--eda-host" {
                if let Some(v) = value() {
                    legacy.extend([arg, v]);
                }
            } else {
                launch.direct = true;
                if arg == "--rtl-project" || arg == "--counter-project" || arg == "--design-db" {
                    if let Some(v) = value() {
                        if arg == "--design-db" {
                            launch.db = Some(v.clone().into());
                        } else {
                            launch.project = Some(v.clone().into());
                        }
                        legacy.extend([arg, v]);
                    }
                } else {
                    legacy.push(arg);
                }
            }
        }
        (launch, legacy)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    Home,
    Module(Module),
    Flow,
    Verify,
    Closure,
    Editor,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Module(Module),
    Agent,
    Flow,
    Layout,
    Pdk,
    Verify,
    Closure,
    Review,
    Db,
    Assistant,
    Netlist,
    Row,
    RtlFlow,
}
#[derive(Debug)]
enum Command {
    Home,
    Launch(Tool),
    Recent(usize, bool),
    Pick,
    Sample,
    Mode(bool),
    BrowseDb,
    Project(PathBuf),
    Output(PathBuf, Option<PathBuf>),
    VerifyOutput(PathBuf),
    Trace(String),
    JumpLayout(String),
    BackToCanvas,
    ReviewRun(PathBuf),
    OpenTrial(PathBuf),
    ToggleTheme,
    Clear,
}
struct Prepared {
    doc: sf_gds::Document,
    saved: Vec<u8>,
    sha: String,
}
fn matches_canvas(project: &Project, app: &App) -> bool {
    project.gds == app.source_path
        && project
            .gds_sha256
            .as_ref()
            .is_none_or(|expected| app.source_sha256.as_ref() == Some(expected))
}

fn same_project(a: &Project, b: &Project) -> bool {
    a.id == b.id
        && a.project == b.project
        && a.project_sha256 == b.project_sha256
        && a.db == b.db
        && a.snapshot_head == b.snapshot_head
        && a.gds == b.gds
        && a.gds_sha256 == b.gds_sha256
        && a.review == b.review
        && a.history == b.history
        && a.profile == b.profile
}

struct Loading {
    owner: Project,
    path: PathBuf,
    target: Tool,
    object: Option<String>,
    // Only a conversation-owned reader expires when its initiating turn ends.
    chat: Option<(u64, &'static str)>,
    rx: mpsc::Receiver<Result<Prepared, String>>,
}
pub(crate) struct Studio {
    app: App,
    screen: Screen,
    shell: interface::Shell,
    chat: chat::Chat,
    agent: bool,
    active: Option<Project>,
    catalog: catalog::Catalog,
    tasks: automation::Automation,
    workspace: workspaces::Workspaces,
    message: String,
    loading: Option<Loading>,
    host: String,
    editor_owner: Option<Project>,
    first: Option<Tool>,
    history_loaded: bool,
    pub(super) appearance: crate::theme::Appearance,
    verification: verification::Manager,
    remote: remote::Remote,
    closure: closure::Closure,
    watch: Vec<PathBuf>,
}
impl Studio {
    pub(crate) fn start(mut app: App, launch: Launch, host: String) -> Self {
        app.manual_document_change = false;
        let (catalog, warning) = catalog::Catalog::open(launch.manifest, launch.user_store);
        let appearance = crate::theme::Appearance::load(catalog.store.as_deref(), launch.dark);
        let mut watch = launch.watch;
        let remote = remote::Remote::new(launch.tracking, catalog.store.as_deref(), &mut watch);
        let mut message = if launch.message.is_empty() {
            warning
        } else {
            launch.message
        };
        let mut active = None;
        if let Some(id) = launch.selection {
            active = catalog.items.iter().find(|p| p.id == id).cloned();
            if active.is_none() {
                message = format!("找不到工程 {id}");
            }
        }
        let mut editor_owner = None;
        if launch.direct {
            active = catalog
                .items
                .iter()
                .find(|p| p.gds.is_some() && matches_canvas(p, &app))
                .cloned()
                .or_else(|| {
                    let primary = launch
                        .project
                        .as_ref()
                        .or(app.source_path.as_ref())
                        .or(launch.db.as_ref())?;
                    let mut p = catalog::local(primary);
                    p.db = launch.db;
                    p.project = launch.project;
                    p.gds = app.source_path.clone();
                    Some(p)
                });
            editor_owner = active.clone();
        }
        let mut closure = closure::Closure::default();
        let mut first = launch.tool.and_then(|name| {
            let result = interface::named(&name);
            if result.is_none() {
                message = format!("未知的工作区 {name}");
            }
            result
        });
        if let Some(root) = launch.hold_results
            && !launch.direct
        {
            if let Some(db) = active.as_ref().and_then(|p| p.db.as_deref()) {
                if let Err(e) = closure.observe(db, root) {
                    message = e;
                }
                first = Some(Tool::Closure);
            } else {
                message = "请同时指定已绑定验证修订的工程。".into();
            }
        }
        let screen = if launch.direct {
            Screen::Editor
        } else if launch.agent {
            Screen::Flow
        } else {
            Screen::Home
        };
        Self {
            app,
            catalog,
            agent: launch.agent,
            screen,
            shell: Default::default(),
            chat: chat::Chat::new(launch.chat, launch.agent),
            active,
            message,
            host,
            editor_owner,
            first,
            tasks: Default::default(),
            workspace: Default::default(),
            loading: None,
            history_loaded: launch.direct,
            appearance,
            verification: Default::default(),
            closure,
            watch,
            remote,
        }
    }
    fn project(&self) -> Option<&Path> {
        self.active.as_ref()?.project.as_deref()
    }
    fn db(&self) -> Option<&Path> {
        self.active.as_ref()?.db.as_deref()
    }
    fn is_current(&self) -> bool {
        match (&self.editor_owner, &self.active) {
            (Some(owner), Some(active)) => {
                same_project(owner, active) && matches_canvas(active, &self.app)
            }
            (None, None) => self.app.source_path.is_none(),
            _ => false,
        }
    }
    // Explicit toolbar opens, saves and resets invalidate requests even if
    // the new document has the same path. Prepared Studio loads bypass this.
    fn refresh_manual_canvas(&mut self) -> bool {
        if !std::mem::take(&mut self.app.manual_document_change) {
            return false;
        }
        self.loading = None;
        self.history_loaded = false;
        self.active = self.app.source_path.as_ref().map(|p| {
            self.catalog
                .items
                .iter()
                .find(|v| matches_canvas(v, &self.app))
                .cloned()
                .unwrap_or_else(|| catalog::local(p))
        });
        if let Some(item) = &self.active {
            let _ = self.catalog.touch(item);
        }
        self.editor_owner = self.active.clone();
        true
    }
    fn ready(&mut self) -> bool {
        if self.tasks.busy() || self.closure.busy() {
            self.message = "请在任务结束后切换工程，或先暂停自动流程。".into();
            return false;
        }
        if self.app.digital.running() || self.app.pdk.busy() {
            self.message = "版图窗口正在执行任务，请在任务完成后切换工程。".into();
            false
        } else {
            true
        }
    }
    fn select(&mut self, p: Project) -> bool {
        self.select_project(p, true)
    }
    // Keep the row under the pointer stable between clicks. Only opening
    // an item commits its position to the recent-projects list.
    fn select_project(&mut self, p: Project, promote: bool) -> bool {
        if self.active.as_ref().is_some_and(|a| same_project(a, &p)) {
            return true;
        }
        if !(self.active.is_none()
            && self.tasks.busy()
            && p.project.is_some()
            && self.tasks.input() == p.project.as_deref())
            && !self.ready()
        {
            return false;
        }
        self.message.clear();
        if promote {
            self.catalog.touch(&p).unwrap_or_else(|e| self.message = e);
        }
        self.loading = None;
        self.active = Some(p);
        self.chat_bind();
        true
    }
    fn sample(&mut self) -> bool {
        let Some(p) = catalog::example() else {
            self.message = "没有找到配套示例。请使用完整发行包或打开自己的工程。".into();
            return false;
        };
        self.select(p)
    }
    // Opening an input explicitly is a new read, even at the same path.
    // Only a chosen run can attach its database, layout and history.
    fn reopen(&mut self, p: Project) -> bool {
        if !self.active.as_ref().is_some_and(|a| same_project(a, &p)) {
            return self.select(p);
        }
        if self.workspace.saving() || !self.ready() {
            return false;
        }
        self.message.clear();
        self.catalog.touch(&p).unwrap_or_else(|e| self.message = e);
        self.active = Some(p);
        self.reset_workspace();
        true
    }
    fn open_file(&mut self, p: PathBuf) {
        if catalog::layout(&p) {
            if self.reopen(catalog::local(&p)) {
                self.load_editor(Tool::Layout, None, true);
            }
        } else if p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            if let Err(e) = catalog::check_project(&p) {
                self.message = e;
                return;
            }
            if self.reopen(catalog::local(&p)) {
                self.screen = if self.agent {
                    Screen::Flow
                } else {
                    Screen::Module(Module::Rtl)
                };
            }
        } else {
            self.message = "请选择 RTL 工程 project.json 或 GDSII 文件。".into();
        }
    }
    fn command(&mut self, cmd: Command) {
        if self.loading.is_some() || self.workspace.saving() {
            return;
        }
        let before = (self.screen, self.agent, self.chat.center);
        self.apply_command(cmd);
        if before != (self.screen, self.agent, self.chat.center) {
            self.chat_navigation();
        }
    }
    fn apply_command(&mut self, cmd: Command) {
        match cmd {
            Command::Home => self.screen = Screen::Home,
            Command::ToggleTheme => unreachable!("theme handled in the UI frame"),
            Command::OpenTrial(dir) => {
                let db = dir.join("db");
                let p = catalog::output(db, None, None);
                if p.review.is_none() {
                    self.message = "没有找到与数据库摘要匹配的检查结果。".into();
                    return;
                }
                if self.select(p) {
                    if !self.watch.contains(&dir) {
                        self.watch.push(dir);
                    }
                    self.verification.reload();
                    self.screen = Screen::Verify;
                }
            }
            Command::ReviewRun(path) => {
                if self.active.as_ref().is_none_or(|p| p.gds.is_none())
                    || (self.is_current() && self.app.dirty)
                {
                    self.message = "请先选择受检版图，保存编辑内容后再核对报告。".into();
                    return;
                }
                if !self.ready() {
                    return;
                }
                if self.is_current() {
                    self.app.open_run(&path);
                } else if let Some(project) = &mut self.active {
                    project.review = Some(path);
                }
                self.open_editor(Tool::Review, None);
            }
            Command::Mode(agent) => {
                let in_flow = self.screen == Screen::Flow;
                self.agent = agent;
                self.chat.center = agent;
                self.chat.focus = agent;
                if !agent {
                    self.tasks.pause();
                }
                self.screen = if agent || in_flow {
                    Screen::Flow
                } else {
                    Screen::Home
                };
            }
            Command::Clear => {
                self.message.clear();
            }
            Command::BackToCanvas => {
                if !self.tasks.busy() && !self.closure.busy() {
                    self.active = self.editor_owner.clone();
                    self.screen = Screen::Editor;
                } else {
                    self.message = "当前流程运行中，请在阶段结束后返回版图。".into();
                }
            }
            Command::Sample => {
                if self.sample() {
                    self.screen = if self.agent {
                        Screen::Flow
                    } else {
                        Screen::Module(Module::Rtl)
                    };
                }
            }
            Command::Pick => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("打开 RTL 工程或 GDS 版图")
                    .add_filter("RTL project / GDSII", &["json", "gds", "gdsii", "strm"])
                    .pick_file()
                {
                    self.open_file(p);
                }
            }
            Command::BrowseDb => {
                if let Some(db) = rfd::FileDialog::new()
                    .set_title("选择包含 r0 的设计数据库")
                    .pick_folder()
                {
                    if !db.join("r0/manifest.json").is_file() {
                        self.message = "此目录缺少 r0/manifest.json，请选择工程的 db 目录。".into();
                        return;
                    }
                    let item = self
                        .catalog
                        .items
                        .iter()
                        .find(|p| p.db.as_ref() == Some(&db))
                        .cloned()
                        .unwrap_or_else(|| catalog::output(db, None, None));
                    if self.reopen(item) {
                        self.open_editor(Tool::Db, None);
                    }
                }
            }
            Command::Project(p) => {
                if let Err(e) = catalog::check_project(&p) {
                    self.message = e;
                    return;
                }
                self.reopen(catalog::local(&p));
            }
            Command::Recent(i, open) => {
                if let Some(p) = self.catalog.items.get(i).cloned() {
                    let target = if p.db.is_some() {
                        Tool::Db
                    } else if p.gds.is_some() {
                        Tool::Layout
                    } else {
                        Tool::Module(Module::Rtl)
                    };
                    if !open {
                        self.select_project(p, false);
                    } else if self.reopen(p) {
                        if target == Tool::Layout {
                            self.load_editor(target, None, true);
                        } else {
                            self.launch(target);
                        }
                    }
                }
            }
            Command::JumpLayout(issue) => self.open_editor(Tool::Layout, Some(issue)),
            Command::Trace(id) => self.open_editor(Tool::Db, Some(id)),
            Command::VerifyOutput(db) => {
                let source = self.tasks.output_project(&db);
                let p = catalog::output(db, None, source);
                if p.gds.is_none() {
                    self.message = "本轮产物缺少 GDS，不能沿用之前的验证结果。".into();
                } else if self.select(p) {
                    self.launch(Tool::Verify);
                }
            }
            Command::Output(db, gds) => {
                if self.db() != Some(&db)
                    || gds.is_some()
                    || self.tasks.output_project(&db).is_some()
                {
                    let source = self.tasks.output_project(&db);
                    let result = catalog::output(db, gds.clone(), source);
                    if !self.select(result) {
                        return;
                    }
                }
                self.open_editor(
                    if gds.is_some() {
                        Tool::Layout
                    } else {
                        Tool::Db
                    },
                    None,
                );
            }
            Command::Launch(t) => self.launch(t),
        }
    }
    fn launch(&mut self, t: Tool) {
        match t {
            Tool::Agent => {
                self.agent = true;
                self.chat.center = true;
                self.chat.focus = true;
                self.screen = Screen::Flow;
            }
            Tool::Flow => {
                self.chat.center = false;
                self.screen = Screen::Flow
            }
            Tool::Verify => self.screen = Screen::Verify,
            Tool::Closure => self.screen = Screen::Closure,
            Tool::Module(m) => {
                if self.active.is_none() {
                    self.sample();
                }
                if self
                    .active
                    .as_ref()
                    .is_some_and(|p| p.project.is_none() && p.db.is_none())
                {
                    self.message =
                        "当前是独立 GDS，没有关联 RTL 和阶段记录。可打开 RTL 工程或载入示例。"
                            .into();
                }
                self.screen = Screen::Module(m);
            }
            _ => self.open_editor(t, None),
        }
    }

    fn open_editor(&mut self, target: Tool, object: Option<String>) {
        self.load_editor(target, object, false);
    }
    fn load_editor(&mut self, target: Tool, object: Option<String>, reopen: bool) {
        if !self.ready() {
            return;
        }
        if reopen || !self.is_current() {
            if matches!(target, Tool::Layout)
                && object.is_some()
                && (self.app.start.is_some()
                    || self.app.placement.is_some()
                    || self.app.layer_popup)
            {
                self.message = "另一份画布有未完成的操作，请先返回版图处理。".into();
                return;
            }
            if !self.app.can_discard() {
                return;
            }
            if let Some(owner) = &self.active
                && let Some(path) = owner.gds.clone()
            {
                let expected = owner.gds_sha256.clone();
                let (tx, rx) = mpsc::channel();
                let src = path.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(prepare(&src, expected.as_deref()));
                });
                self.loading = Some(Loading {
                    owner: owner.clone(),
                    path,
                    target,
                    object,
                    chat: None,
                    rx,
                });
                return;
            }
            self.replace(None);
        }
        self.activate(target, object);
    }
    fn replace(&mut self, loaded: Option<(PathBuf, Prepared)>) {
        let mut next = if let Some((path, loaded)) = loaded {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut app = App::prepared(loaded.doc, name, loaded.saved);
            app.source_sha256 = Some(loaded.sha);
            app.source_path = Some(path);
            app
        } else {
            App::from_doc(
                sf_gds::Editor::blank().into_document(),
                "untitled.gds".into(),
            )
        };
        next.assistant = self.app.assistant.fresh();
        next.assistant.open = false;
        next.digital.row_host(&self.host);
        self.app = next;
        self.history_loaded = false;
        self.editor_owner = self.active.clone();
        if let Some(p) = &self.active {
            if let Some(profile) = &p.profile {
                self.app.pdk.open_kit(
                    profile.clone(),
                    self.host.clone(),
                    self.app.editor.snapshot(),
                    self.app.source_sha256.clone(),
                );
                self.app.pdk.open = false;
            }
            if let Some(project) = &p.project {
                self.app.digital.counter_project(project.clone());
                self.app.digital.open = false;
            }
            if let Some(report) = &p.review {
                self.app.open_run(report);
                self.app.review.open = false;
            }
        }
    }
    fn activate(&mut self, target: Tool, object: Option<String>) {
        self.screen = Screen::Editor;
        let app = &mut self.app;
        app.digital.open = false;
        app.pdk.open = false;
        app.assistant.open = false;
        app.review.open = false;
        match target {
            Tool::Layout if object.is_some() => {
                let target = app.logic_probe(object.as_deref().unwrap_or_default());
                app.show_probe(target);
            }
            Tool::Assistant => app.assistant.open = true,
            Tool::Pdk | Tool::Verify => app.pdk.open = true,
            Tool::Review => app.review.open = true,
            Tool::Netlist => app.digital.studio_page(digital::Page::Netlist),
            Tool::Row => app.digital.studio_page(digital::Page::Row),
            Tool::RtlFlow => {
                if !self.history_loaded
                    && let Some(path) = self.active.as_ref().and_then(|p| p.history.as_ref())
                {
                    app.digital.counter_history(path);
                    self.history_loaded = true;
                }
                app.digital.studio_page(digital::Page::Counter);
            }
            Tool::Db => {
                if let Some(path) = self.active.as_ref().and_then(|p| p.db.clone()) {
                    app.digital.design_db(path, object);
                } else {
                    app.digital.studio_page(digital::Page::Database);
                }
            }
            _ => {}
        }
    }
    fn poll_load(&mut self, ctx: &Context) {
        self.guard_chat_editor();
        let Some(job) = &self.loading else { return };
        if !self
            .active
            .as_ref()
            .is_some_and(|p| same_project(&job.owner, p))
            || self.app.manual_document_change
            || (job.chat.is_some() && self.app.dirty)
        {
            self.loading = None;
            self.message = "工程或画布已更改，已取消原版图请求。".into();
            ctx.request_repaint();
            return;
        }
        let result = match job.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(75));
                return;
            }
            Err(_) => Err("版图加载线程已退出。".into()),
        };
        let job = self.loading.take().expect("pending reader");
        match result {
            Ok(data) => {
                self.replace(Some((job.path, data)));
                self.activate(job.target, job.object);
                if job.chat.is_some() {
                    self.bind_chat_probe();
                }
            }
            Err(e) => {
                if self.app.source_path.as_ref() == Some(&job.path)
                    && let Some(previous) = &mut self.editor_owner
                {
                    // Keep the old document reachable via Back to canvas, but
                    // do not reuse it as a fresh open of an unpinned filename.
                    previous.gds_sha256.clone_from(&self.app.source_sha256);
                    self.message = format!("重新载入失败，仍保留先前画布。{e}");
                } else {
                    self.message = e;
                }
            }
        }
        ctx.request_repaint();
    }
}
fn prepare(path: &Path, expected: Option<&str>) -> Result<Prepared, String> {
    let bytes = fs::read(path).map_err(|e| format!("{} · {e}", path.display()))?;
    let sha = sf_core::sha256::digest(&bytes);
    if expected.is_some_and(|e| e != sha) {
        return Err("版图与最近工程的快照不一致。请通过打开文件单独检查新版。".into());
    }
    let doc = sf_gds::decode(&bytes).map_err(|e| e.to_string())?;
    if doc.layout().cells.is_empty() {
        return Err("版图中没有可打开的单元。".into());
    }
    drop(bytes);
    let saved = doc.encode();
    Ok(Prepared { doc, saved, sha })
}

impl eframe::App for Studio {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.tasks.poll(ctx);
        self.closure.poll(ctx);
        self.resolve_eco_preview();
        if let Some(tool) = self.first.take() {
            self.launch(tool);
        }
        self.poll_load(ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.closure.busy() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.message = "正在生成或复查候选，任务完成后可以退出。".into();
            } else if self.tasks.busy() {
                self.tasks.stop();
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.message = "已请求暂停。当前阶段结束后可以退出。".into();
            } else if self.workspace.saving()
                || (self.workspace.has_drafts()
                    && rfd::MessageDialog::new()
                        .set_title("SiliconForge Studio")
                        .set_description(
                            "工程中还有未另存的 RTL 或实现参数草稿。放弃这些草稿并退出？",
                        )
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .set_level(rfd::MessageLevel::Warning)
                        .show()
                        != rfd::MessageDialogResult::Yes)
                || !self.app.can_discard()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if self.screen == Screen::Editor {
            self.editor_panels(ctx);
            self.app.editor_body(ctx);
            self.loading_dialog(ctx);
            if ctx
                .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("sf.theme.toggle")))
                .unwrap_or(false)
                && let Err(e) = self.appearance.toggle(ctx)
            {
                self.app.error = Some(format!("主题偏好未保存 · {e}"));
            }
            if std::mem::take(&mut self.app.go_home) {
                self.app.digital.open = false;
                self.app.pdk.open = false;
                self.screen = Screen::Home;
                ctx.request_repaint();
            }
            self.chat_tick(ctx);
            return;
        }
        self.app.digital.tick(ctx);
        if self.app.pdk.busy() {
            self.app.pdk_window(ctx);
        }
        if self.loading.is_none()
            && !self.workspace.saving()
            && let Some(path) =
                ctx.input(|i| i.raw.dropped_files.first().and_then(|x| x.path.clone()))
        {
            self.open_file(path);
        }
        if self.screen != Screen::Editor {
            self.show(ctx);
        }
    }
}
