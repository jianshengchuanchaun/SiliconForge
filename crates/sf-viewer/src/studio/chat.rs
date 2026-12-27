//! One project-bound conversation for the full workbench and the editor dock.
use super::*;
use crate::{layout_chat::LayoutAction as L, workspaces::ChatAction as W};
use sf_agent::dialog::{self, Request as R};
use std::time::Instant;
mod local;
#[cfg(test)]
mod tests;
mod trace;
mod view;
pub(crate) use view::chat_button;
pub(super) use view::{ime_input, marked_text};
type Answer = Result<String, String>;
#[derive(Default)]
struct Binding {
    project: Option<Project>,
    detached_input: Option<(&'static str, PathBuf)>,
}
impl Binding {
    fn matches(&self, active: Option<&Project>, input: Option<(&str, &Path)>) -> bool {
        let detached = self
            .detached_input
            .as_ref()
            .map(|(scope, path)| (*scope, path.as_path()));
        input == detached
            && match (&self.project, active) {
                (Some(prev), Some(next)) => same_project(prev, next),
                (None, None) => true,
                _ => false,
            }
    }
}
struct Turn {
    question: String,
    step: Option<(usize, usize)>,
    source: &'static str,
    model: bool,
    result: Option<Answer>,
}
enum Signal {
    Send(&'static str, String),
    Draft(&'static str),
    Next,
    Tab(usize),
    Center,
}
struct ProbeRequest {
    target: String,
    started: Instant,
}
impl ProbeRequest {
    fn expired(&self) -> bool {
        self.started.elapsed() >= Duration::from_secs(30)
    }
}
enum Pending {
    Model(&'static str, u64, mpsc::Receiver<Answer>),
    Read(Module, R, Instant),
    Trace(&'static str, Instant, mpsc::Receiver<Answer>),
    Editor(&'static str, Option<ProbeRequest>),
}
struct Steps {
    items: Vec<String>,
    next: usize,
    scope: &'static str,
}
#[derive(Default)]
pub(super) struct Chat {
    pub(super) open: bool,
    pub(super) center: bool,
    owner: Binding,
    awaiting_eco: bool,
    epoch: u64,
    tab_epoch: u64,
    editor_seq: u64,
    pub(super) focus: bool,
    draft: String,
    preedit: Option<String>,
    history: Vec<Turn>,
    scroll: bool,
    signal: Option<Signal>,
    pending: Option<Pending>,
    // Keep the connection binding through follow-up reads and GDS loads.
    model_generation: Option<u64>,
    worker: Option<std::thread::JoinHandle<()>>,
    steps: Option<Steps>,
    path: Option<workspaces::TimingSelection>,
    node_page: Option<usize>,
    trace_worker: Option<std::thread::JoinHandle<()>>,
    model: bool,
}
impl Chat {
    pub(super) fn new(open: bool, center: bool) -> Self {
        Self {
            open,
            center,
            focus: open || center,
            ..Default::default()
        }
    }
    pub(super) fn toggle(&mut self) {
        self.open = !self.open;
        self.focus = self.open;
    }
    fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.draft.clear();
        self.preedit = None;
        self.history.clear();
        self.awaiting_eco = false;
        self.path = None;
        self.node_page = None;
        self.signal = None;
        self.pending = None;
        self.model_generation = None;
        self.steps = None;
        self.focus = true;
    }
    fn finish(&mut self, result: Answer) {
        if result.is_err() {
            self.steps = None;
        }
        if let Some(t) = self.history.last_mut() {
            t.result = Some(result);
        }
        self.scroll = true;
        self.pending = None;
        self.model_generation = None;
    }
}
fn caption(scope: &str) -> &'static str {
    match scope {
        "home" => "工作台",
        "rtl" => "RTL 编辑",
        "synthesis" => "逻辑综合",
        "floorplan" => "布图规划",
        "placement" => "单元布局",
        "cts" => "时钟树",
        "routing" => "布线",
        "timing" => "时序分析",
        "layout" => "版图编辑",
        "verify" => "验证管理器",
        "closure" => "自动修复与收敛",
        "flow" => "运行流程",
        "db" => "设计数据库",
        "row" => "单元行",
        "netlist" => "网表实现",
        "rtl-flow" => "RTL 验证流程",
        "review" => "人工复核",
        "pdk" => "工艺库",
        "assistant" => "AI 讨论",
        _ => "Agent 中心",
    }
}
fn examples(scope: &str) -> [&'static str; 3] {
    match scope {
        "rtl" => ["检查 RTL 语法", "查看当前模块", "跳到第 1 行"],
        "timing" => ["查看 Hold 关键路径", "对比填充前后时序", "切换到 Setup"],
        "layout" => ["当前版图有多少图层", "适配窗口", "显示所有图层"],
        "verify" => [
            "查看验证摘要",
            "定位最近修复记录的 RTL",
            "定位最近修复记录的版图",
        ],
        "closure" => ["查看当前状态", "查看 ECO 排名", "打开时序分析"],
        "flow" => ["查看任务状态", "打开运行记录", "只跑到布局"],
        "db" => ["查看摘要", "查找 net:clk", "打开逻辑综合"],
        "pdk" | "review" => ["查看当前状态", "打开版图", "打开验证管理器"],
        "synthesis" | "placement" | "routing" | "cts" => {
            ["查看当前模块", "查找 clk", "打开时序分析"]
        }
        "home" | "agent" => ["查看工程概况", "检查 RTL 语法", "查看最差 Hold 路径"],
        _ => ["查看当前状态", "打开验证管理器", "打开版图"],
    }
}
impl Studio {
    fn detached_input(&self) -> Option<(&'static str, &Path)> {
        let scope = self.scope();
        let (expected, actual) = match scope {
            "db" => (self.db(), self.app.digital.chat_db_root()?),
            "rtl-flow" => (self.project(), self.app.digital.chat_rtl_input()?),
            _ => return None,
        };
        if expected.is_some_and(|path| {
            path == actual
                || std::path::absolute(path)
                    .is_ok_and(|p| std::path::absolute(actual).is_ok_and(|a| a == p))
        }) {
            return None;
        }
        Some((scope, actual))
    }
    fn chat_model_invalid(&self) -> bool {
        self.chat.model_generation.is_some_and(|g| {
            !self.chat.model || self.tasks.chat_generation() != g || self.tasks.busy()
        })
    }
    // UI navigation takes precedence over delayed replies and queued clicks.
    // Calls made by the confirmed step itself use launch/open_tab directly.
    pub(super) fn chat_navigation(&mut self) {
        if self.chat.pending.is_some() {
            self.chat
                .finish(Err("已切换页面，上一条请求已取消。".into()));
        }
        self.chat.signal = None;
        self.chat.steps = None;
        self.tasks.chat_uncheck_ballot();
        self.guard_chat_editor();
    }
    pub(super) fn cancel_chat_load(&mut self) {
        if self.loading.as_ref().is_some_and(|job| job.chat.is_some()) {
            self.loading = None;
            self.chat.signal = None;
            self.chat
                .finish(Err("已取消载入，忽略本次读取结果和后续步骤。".into()));
        }
    }
    pub(super) fn bind_chat_probe(&mut self) {
        if let Some(Pending::Editor(_, Some(request))) = &mut self.chat.pending
            && let Some(probe) = &mut self.app.probe
        {
            // Count canvas wait separately from the background GDS reader.
            request.started = Instant::now();
            probe.bind_chat(self.chat.editor_seq);
        }
    }
    // A delayed GDS reader and an undrawn focus belong to one turn. Dropping
    // its receiver ignores a queued reply even if the worker has finished.
    pub(super) fn guard_chat_editor(&mut self) {
        let reader = self.loading.as_ref().and_then(|job| job.chat);
        let queued = self
            .app
            .probe
            .as_ref()
            .and_then(|probe| probe.queued_chat());
        if reader.is_none() && queued.is_none() {
            return;
        }
        let seq = self.chat.editor_seq;
        let navigating = self.chat.tab_epoch != self.tasks.chat_tab_epoch()
            || matches!(self.chat.signal, Some(Signal::Center | Signal::Tab(_)));
        if matches!(self.chat.pending, Some(Pending::Editor(..))) {
            let failure = if self.chat_model_invalid() {
                Some("工具或连接已变更，已忽略此前模型的回复。")
            } else if navigating
                || reader.is_some_and(|(id, origin)| id == seq && origin != self.scope())
            {
                Some("已切换页面，上一条请求已取消。")
            } else if queued == Some(seq) {
                if self.scope() != "layout" || self.app.go_home || self.app.manual_document_change {
                    Some("已切换页面，取消版图定位。")
                } else if self.app.dirty
                    || self.app.start.is_some()
                    || self.app.placement.is_some()
                    || self.app.layer_popup
                    || self.app.review.locator.visible()
                {
                    Some("画布编辑或 DRC 定位已接管视图。")
                } else if matches!(
                    &self.chat.pending,
                    Some(Pending::Editor(_, Some(p))) if p.expired()
                ) {
                    Some("目标未显示在当前画布中，请重新定位。")
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(reason) = failure {
                self.chat.finish(Err(reason.into()));
            }
        }
        if reader.is_some_and(|(id, _)| {
            id != seq || !matches!(self.chat.pending, Some(Pending::Editor(..)))
        }) {
            self.loading = None;
        }
        if queued.is_some_and(|id| {
            id != seq || !matches!(self.chat.pending, Some(Pending::Editor(_, Some(_))))
        }) {
            self.app.probe = None;
        }
    }
    fn reset_conversation(&mut self) {
        let input = self
            .detached_input()
            .map(|(scope, path)| (scope, path.to_owned()));
        self.tasks.chat_rebind(self.active.as_ref());
        self.chat.clear();
        self.chat.owner = Binding {
            project: self.active.clone(),
            detached_input: input,
        };
        self.chat.model = false;
        self.guard_chat_editor();
    }
    pub(super) fn reset_workspace(&mut self) {
        self.workspace.bind_project(self.active.as_ref());
        self.reset_conversation();
        self.verification.reload();
    }
    pub(super) fn chat_bind(&mut self) {
        let changed = self.refresh_manual_canvas();
        if changed
            || !self
                .chat
                .owner
                .matches(self.active.as_ref(), self.detached_input())
        {
            self.reset_workspace();
        } else if self.workspace.take_refresh() {
            // The new reader already owns this refresh. Revoke only the old
            // conversation and preview, never cancel the just-started read.
            let draft = std::mem::take(&mut self.chat.draft);
            self.reset_conversation();
            self.chat.draft = draft;
            self.chat.focus = false;
            self.verification.reload();
        }
        if self.chat.tab_epoch != self.tasks.chat_tab_epoch() {
            self.chat.tab_epoch = self.tasks.chat_tab_epoch();
            self.chat_navigation();
        }
        if !self.agent || self.screen != Screen::Flow || self.chat_center() {
            self.tasks.chat_uncheck_ballot();
        }
        if self.chat.path.is_none() && self.app.probe.as_ref().is_some_and(|p| p.is_trace()) {
            self.app.probe = None;
        }
        self.guard_chat_editor();
    }
    pub(super) fn chat_center(&self) -> bool {
        self.screen == Screen::Flow && self.agent && self.chat.center
    }
    fn scope(&self) -> &'static str {
        match self.screen {
            Screen::Editor => self.app.chat_tool(),
            Screen::Home => "home",
            Screen::Verify => "verify",
            Screen::Closure => "closure",
            Screen::Flow if self.chat_center() => "agent",
            Screen::Flow => "flow",
            Screen::Module(m) => match m {
                Module::Rtl => "rtl",
                Module::Synthesis => "synthesis",
                Module::Floorplan => "floorplan",
                Module::Placement => "placement",
                Module::Cts => "cts",
                Module::Routing => "routing",
                Module::Timing => "timing",
                Module::Verification => "verify",
            },
        }
    }
    fn current_module(&self) -> Option<Module> {
        match self.screen {
            Screen::Verify => Some(Module::Verification),
            Screen::Module(m) => Some(m),
            _ => None,
        }
    }
    fn open_tab(&mut self, tab: usize) {
        self.agent = true;
        self.chat.center = false;
        self.screen = Screen::Flow;
        self.tasks.chat_tab(tab);
        self.chat.tab_epoch = self.tasks.chat_tab_epoch();
    }
    pub(super) fn resolve_eco_preview(&mut self) {
        if !self.chat.awaiting_eco || self.closure.busy() {
            return;
        }
        self.chat.awaiting_eco = false;
        if self.chat.pending.is_some()
            || !self
                .chat
                .owner
                .matches(self.active.as_ref(), self.detached_input())
        {
            return;
        }
        let db = self.db().map(Path::to_owned);
        let reply = self.closure.chat(db.as_deref(), None);
        self.chat.finish(reply);
    }
    fn working(&mut self) {
        self.chat.open = true;
        self.chat.focus = true;
    }
    fn submit(&mut self, ctx: &Context, text: String) {
        self.send_turn(ctx, text, false)
    }
    fn send_turn(&mut self, ctx: &Context, text: String, advance: bool) {
        if self.chat.pending.is_some() || text.trim().is_empty() {
            return;
        }
        let scope = self.scope();
        if text.chars().count() > 512 {
            self.chat.draft = text;
            return;
        }
        let mut q = text.trim().to_owned();
        let advance = advance
            || (self.chat.steps.is_some()
                && matches!(q.as_str(), "下一步" | "继续" | "继续下一步"));
        let mut step = None;
        if advance {
            let Some(plan) = &mut self.chat.steps else {
                return;
            };
            if plan.scope != scope {
                self.chat.steps = None;
                return;
            }
            q.clone_from(&plan.items[plan.next]);
            plan.next += 1;
            step = Some((plan.next, plan.items.len()));
            if plan.next == plan.items.len() {
                self.chat.steps = None;
            }
        }
        let cancel = !advance
            && self.chat.steps.is_some()
            && matches!(q.as_str(), "取消" | "取消步骤" | "停止");
        if !advance {
            self.chat.steps = None;
        }
        if self.chat.history.len() >= 40 {
            self.chat.history.remove(0);
        }
        self.chat.node_page = None;
        self.chat.awaiting_eco = false;
        self.chat.history.push(Turn {
            question: q.clone(),
            step,
            source: scope,
            model: false,
            result: None,
        });
        self.chat.scroll = true;
        let answer = if cancel {
            Ok("已取消后续步骤。".into())
        } else if self.detached_input().is_some() {
            Err("浮窗中的输入与当前工程不一致。请在工作台选择对应工程，或关闭浮窗后继续。".into())
        } else if step.is_some() {
            dialog::parse(&q)
                .ok_or_else(|| "步骤无法识别。".into())
                .and_then(|r| self.perform(r))
        } else {
            self.interpret(ctx, scope, &q)
        };
        if self.chat.pending.is_none() {
            self.complete_turn(answer);
        }
        ctx.request_repaint();
    }
    fn complete_turn(&mut self, answer: Answer) {
        let scope = self.scope();
        if let Some(s) = &mut self.chat.steps {
            s.scope = scope;
        }
        if answer.is_ok()
            && let Some(turn) = self.chat.history.last_mut()
        {
            turn.source = scope;
        }
        self.chat.finish(answer);
    }
    fn interpret(&mut self, ctx: &Context, scope: &'static str, q: &str) -> Answer {
        let parsed = dialog::parse(q);
        if !matches!(parsed, Some(R::Plan))
            && let Some(items) = dialog::steps(q)?
        {
            let lines = items
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}. {s}", i + 1))
                .collect::<Vec<_>>()
                .join("\n");
            self.chat.steps = Some(Steps {
                items,
                next: 0,
                scope,
            });
            return Ok(format!(
                "待确认 · 仅查看\n{lines}\n逐步确认，失败即停。发送新问题会结束这组步骤。"
            ));
        }
        if let Some(req) = parsed {
            self.perform(req)
        } else if q.contains("节点") && self.chat.path.is_some() {
            Err("未更改路径。可说「查看这条路径的节点」或用正整数指定位置，例如「定位第 8 个节点」。".into())
        } else if self.chat.model {
            self.ask_local(ctx, scope, q)
        } else {
            Err(format!(
                "没有执行操作。可以说「{}」或「{}」，也可以在连接管理启动本机 Qwen 处理其他问法。",
                examples(scope)[0],
                examples(scope)[1]
            ))
        }
    }
    fn read_module(&mut self, m: Module, r: R) -> Answer {
        if self.db().is_none() && self.project().is_none() {
            return Err("请先打开 RTL 工程或带实现记录的设计库。".into());
        }
        if self.current_module() != Some(m) || self.workspace.chat_loading() {
            self.launch(if m == Module::Verification {
                Tool::Verify
            } else {
                Tool::Module(m)
            });
            self.working();
            self.chat.pending = Some(Pending::Read(m, r, Instant::now()));
            return Ok(String::new());
        }
        if !self.workspace.chat_ready(self.project(), self.db()) {
            return Err(self.workspace.chat_read_error(self.project(), self.db()));
        }
        let action = match r {
            R::Check => W::CheckSyntax,
            R::Line(n) => W::JumpLine(n),
            R::Find(s) => W::Find(s),
            // Model HOLD/SETUP codes explicitly mean "worst", regardless
            // of a previously selected row. Keep direct scoped requests intact.
            R::Timing {
                hold: Some(hold),
                post,
                temp: None,
            } if self.chat.history.last().is_some_and(|turn| turn.model) => {
                W::WorstTiming { hold, post }
            }
            R::Timing { hold, post, temp } => W::Timing {
                hold,
                post_fill: post,
                corner: temp,
            },
            R::WorstTiming { hold, post } => W::WorstTiming { hold, post },
            R::CompareTiming { hold, temp } => {
                return self.workspace.chat_show_comparison(hold, temp);
            }
            R::Critical => W::Critical,
            R::Finding { layout } => match self.workspace.chat_finding(layout)? {
                workspaces::Action::JumpLayout(issue) => {
                    return self.chat_editor("layout", Some(issue));
                }
                workspaces::Action::JumpRtl => {
                    self.launch(Tool::Module(Module::Rtl));
                    self.working();
                    return Ok("已按最近修复记录定位到 RTL，行号栏标出了对应位置。".into());
                }
                _ => return Err("该记录没有可用定位信息。".into()),
            },
            R::Summary => W::Summary,
            _ => return Err("当前工作区不支持这项操作。".into()),
        };
        let remember = matches!(
            action,
            W::Timing { .. } | W::Critical | W::WorstTiming { .. }
        );
        let reply = self.workspace.chat_action(m, action)?;
        if remember {
            self.chat.path = self.workspace.chat_selected_path();
        }
        Ok(reply)
    }
    fn chat_editor(&mut self, target: &'static str, issue: Option<String>) -> Answer {
        let tool = interface::named(target).ok_or("工具不可用")?;
        if self.loading.is_some() {
            return Err("请等待当前版图载入结束。".into());
        }
        if !self.ready() {
            return Err(self.message.clone());
        }
        if !self.is_current() && self.app.dirty {
            return Err("另一份版图有未保存的修改，请先返回版图保存副本。".into());
        }
        if target == "layout"
            && self.active.as_ref().is_none_or(|a| a.gds.is_none())
            && !(self.screen == Screen::Editor && self.is_current() && issue.is_none())
        {
            return Err("当前工程没有关联 GDS，请先生成或打开版图。".into());
        }
        if issue.is_some() {
            if self.is_current() {
                self.app.prepare_probe()?;
            } else if self.app.start.is_some()
                || self.app.placement.is_some()
                || self.app.layer_popup
            {
                return Err("另一份画布有未完成的操作，请先返回版图处理。".into());
            }
        }
        let locating = issue.as_ref().map(|raw| ProbeRequest {
            target: raw.clone(),
            started: Instant::now(),
        });
        let origin = self.scope();
        self.chat.editor_seq = self.chat.editor_seq.wrapping_add(1);
        self.open_editor(tool, issue);
        self.working();
        self.chat.pending = Some(Pending::Editor(target, locating));
        if let Some(job) = &mut self.loading {
            job.chat = Some((self.chat.editor_seq, origin));
        } else {
            self.bind_chat_probe();
        }
        Ok(String::new())
    }
    fn summary(&mut self) -> Answer {
        if let Some(m) = self.current_module() {
            return self.read_module(m, R::Summary);
        }
        match self.screen {
            Screen::Editor => self.app.chat_tool_summary(),
            Screen::Closure => self
                .closure
                .chat(self.active.as_ref().and_then(|p| p.db.as_deref()), None),
            Screen::Flow if !self.chat_center() => {
                Ok(self.tasks.chat_status_for(self.project(), self.db()))
            }
            _ => self.project_summary(),
        }
    }
    fn project_summary(&self) -> Answer {
        let p = self
            .active
            .as_ref()
            .ok_or("请在工作台选择一个工程，也可以点击「打开工程」。")?;
        let mut items = Vec::new();
        if p.project.is_some() {
            items.push("RTL")
        }
        if p.db.is_some() {
            items.push("设计库")
        }
        if p.gds.is_some() {
            items.push("GDS")
        }
        if p.review.is_some() {
            items.push("验证报告")
        }
        Ok(format!(
            "{}\n{}\n已关联{}。\n{}",
            p.title,
            p.subtitle,
            items.join("、"),
            self.tasks.chat_history(self.db())
        ))
    }
    fn perform(&mut self, r: R) -> Answer {
        use super::Tool as Target;
        use R::*;
        let scope = self.scope();
        match r {
            Help => Ok(format!(
                "{}可以尝试\n{}\n执行流程前需要在任务编排确认。",
                caption(scope),
                examples(scope).join("\n")
            )),
            Summary => self.summary(),
            ProjectInfo => self.project_summary(),
            VerifyInfo => self.read_module(Module::Verification, R::Summary),
            LayoutInfo if scope == "layout" => self.app.chat_tool_summary(),
            LayoutInfo => Err("请先打开版图，再查询当前图层。".into()),
            Status => Ok(self.tasks.chat_status_for(self.project(), self.db())),
            History => Ok(self.tasks.chat_history(self.db())),
            Pause => self.tasks.chat_pause_for(
                self.active.as_ref().and_then(|p| p.project.as_deref()),
                self.active.as_ref().and_then(|p| p.db.as_deref()),
            ),
            Plan => {
                // A rejected replacement must not leave the previous plan armed.
                self.tasks.chat_discard_preview();
                if self.workspace.has_drafts() || self.app.dirty {
                    return Err("有未保存的草稿或版图，请先另存副本再生成计划。".into());
                }
                let text = &self.chat.history.last().ok_or("没有输入任务")?.question;
                let answer = self.tasks.chat_plan(
                    self.active.as_ref().and_then(|p| p.project.as_deref()),
                    text,
                )?;
                self.open_tab(1);
                self.working();
                Ok(answer)
            }
            Tab(tab) => {
                self.open_tab(tab);
                self.working();
                Ok(format!(
                    "已打开{}。",
                    ["连接管理", "任务编排", "运行记录"][tab]
                ))
            }
            Open(key) => {
                if key == "home" {
                    self.apply_command(Command::Home)
                } else {
                    let tool = interface::named(key).ok_or("未找到工具")?;
                    if matches!(tool, Target::Module(_))
                        && self.project().is_none()
                        && self.db().is_none()
                    {
                        return Err("请先打开工程或选择已有设计库。".into());
                    }
                    if !matches!(
                        tool,
                        Target::Module(_)
                            | Target::Flow
                            | Target::Closure
                            | Target::Agent
                            | Target::Verify
                    ) {
                        return self.chat_editor(key, None);
                    }
                    self.launch(tool);
                }
                self.working();
                Ok(format!("已打开{}。", caption(key)))
            }
            Budget(n) if self.screen == Screen::Closure => self
                .closure
                .chat(self.active.as_ref().and_then(|p| p.db.as_deref()), Some(n)),
            Budget(_) => Err("请先打开自动修复与收敛。".into()),
            Check | Line(_) => self.read_module(Module::Rtl, r),
            Timing { .. } | WorstTiming { .. } | Critical => {
                self.chat.path = None;
                self.read_module(Module::Timing, r)
            }
            CompareTiming { .. } => self.read_module(Module::Timing, r),
            TracePath { hold, focus } => self.start_trace(hold, focus),
            LayoutDiff(key) => {
                let db = self.db().ok_or("缺少设计库")?.to_owned();
                let s = self.closure.show_diff(&db, key)?;
                self.launch(Target::Closure);
                Ok(s)
            }
            EcoReport => {
                let db = self.db().ok_or("缺少设计库")?.to_owned();
                let answer = self.closure.chat(Some(&db), None)?;
                self.launch(Target::Closure);
                Ok(answer)
            }
            HoldEcoPreview | PortfolioPreview => {
                let legacy = matches!(r, HoldEcoPreview);
                if self.db().is_none() {
                    return Err("请先选择已完成时序分析的设计库。".into());
                }
                if self.workspace.has_drafts() || self.app.dirty {
                    return Err("请先另存未保存的草稿或版图，再预览 Hold 优化方案。".into());
                }
                let db = self.db().ok_or("缺少设计库")?.to_owned();
                let ready = self.closure.preview_hold(&db, legacy)?;
                self.chat.awaiting_eco = ready;
                self.launch(Target::Closure);
                self.working();
                if !legacy {
                    return Ok(if ready {"正在预览三种 ECO 策略。Hold ≥ 100 ps，Setup ≥ 1.80 ns，面积增长 ≤ 1%。尚未启动物理复验。"}else{"请先打开具备填充和物理复验记录的工程。"}.into());
                }
                Ok(if ready {"正在计算三套 Hold ECO 方案 · 目标 80 ps。\n只读分析各工况端点，尚未启动物理复验。"}
                    else {"Hold ECO 目标 80 ps。请先选择已填充、已验证的设计库，尚未启动任务。"}.into())
            }
            Finding { .. } => self.read_module(Module::Verification, r),
            Find(ref q) if self.screen == Screen::Editor => self.app.chat_tool_find(q),
            Find(_) => self.read_module(self.current_module().ok_or("请先选择要搜索的工具。")?, r),
            _ if scope != "layout" => Err("请先打开版图编辑器再操作画布。".into()),
            _ => self.app.layout_chat(match r {
                Fit => L::Fit,
                Zoom(on) => L::Zoom(on),
                Grid(on) => L::Grid(on),
                Solo(a, b) => L::Solo(a, b),
                ShowAll => L::ShowAll,
                Tool(t) => L::SelectTool(t.into()),
                Back => L::Back,
                _ => unreachable!(),
            }),
        }
    }
    fn poll_chat(&mut self, ctx: &Context, p: Pending) -> Answer {
        match p {
            Pending::Trace(scope, started, rx) => {
                if scope != self.scope() || self.app.dirty || self.workspace.has_drafts() {
                    return Err("页面或工程已更改，已取消路径高亮。".into());
                }
                if started.elapsed().as_secs() >= 90 {
                    return Err("版图路径解析超时，未切换画布。".into());
                }
                match rx.try_recv() {
                    Ok(issue) => {
                        if self.chat.path.is_none()
                            || (scope == "timing"
                                && self.workspace.chat_selected_path() != self.chat.path)
                        {
                            return Err("解析期间选中的关键路径已变化，请重新查询。".into());
                        }
                        return self.chat_editor("layout", Some(issue?));
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return Err("路径解析已中止。".into()),
                    Err(mpsc::TryRecvError::Empty) => {
                        self.chat.pending = Some(Pending::Trace(scope, started, rx));
                    }
                }
            }
            Pending::Read(m, r, started) => {
                if self.current_module() != Some(m) {
                    return Err("页面已切换，原请求已取消。".into());
                }
                if self.workspace.chat_ready(self.project(), self.db())
                    || !self.workspace.chat_loading()
                {
                    return self.read_module(m, r);
                }
                if started.elapsed().as_secs() >= 30 {
                    return Err("未能读取当前工程，请核对页面中的提示后重试。".into());
                }
                self.chat.pending = Some(Pending::Read(m, r, started));
            }
            Pending::Editor(target, locating) => {
                if self.loading.is_none() {
                    if self.screen != Screen::Editor || self.scope() != target || !self.is_current()
                    {
                        return Err(if self.message.is_empty() {
                            "未能打开指定工具。".into()
                        } else {
                            self.message.clone()
                        });
                    }
                    if let Some(msg) = &self.app.error {
                        return Err(msg.clone());
                    }
                    if let Some(request) = locating {
                        if self.app.dirty
                            || self.app.start.is_some()
                            || self.app.review.locator.visible()
                        {
                            return Err("画布编辑或 DRC 定位已接管视图。".into());
                        }
                        let expected = self.app.logic_probe(&request.target)?;
                        let probe = self
                            .app
                            .probe
                            .as_ref()
                            .filter(|p| p.same_target(&expected))
                            .ok_or("定位目标已更改或高亮已清除，请重新定位。")?;
                        if probe.visible() {
                            if probe.is_trace() {
                                return Ok(probe.description());
                            }
                            return Ok(format!(
                                "已核对版图并定位最近修复记录，高亮框标出对应位置。\n{}",
                                probe.description()
                            ));
                        }
                        if !probe.waiting() || request.expired() {
                            return Err("目标未显示在当前画布中，请重新定位。".into());
                        }
                        self.chat.pending = Some(Pending::Editor(target, Some(request)));
                        ctx.request_repaint_after(Duration::from_millis(90));
                        return Ok(String::new());
                    }
                    return Ok(format!("已打开{}。", caption(target)));
                }
                self.chat.pending = Some(Pending::Editor(target, locating));
            }
            Pending::Model(scope, generation, rx) => {
                if !self.chat.model
                    || self.scope() != scope
                    || self.tasks.chat_generation() != generation
                    || self.tasks.busy()
                {
                    return Err("工具或连接已变更，已忽略此前模型的回复。".into());
                }
                match rx.try_recv() {
                    Ok(reply) => {
                        self.chat.model_generation = Some(generation);
                        return self.model_reply(&reply?);
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        return Err("推理线程已退出，请重新连接本机模型。".into());
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        self.chat.pending = Some(Pending::Model(scope, generation, rx))
                    }
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(90));
        Ok(String::new())
    }
    pub(super) fn chat_tick(&mut self, ctx: &Context) {
        self.chat_bind();
        if (!self.chat.open && !self.chat_center()) || self.loading.is_some() {
            self.chat.preedit = None;
        }
        if self.chat_model_invalid() {
            self.chat
                .finish(Err("工具或连接已变更，已忽略此前模型的回复。".into()));
        }
        if self.workspace.saving() || self.loading.as_ref().is_some_and(|job| job.chat.is_none()) {
            if self.chat.pending.is_some() {
                self.chat
                    .finish(Err("工程正在保存或载入，已取消上一条请求。".into()));
            }
            self.chat.steps = None;
            self.chat.signal = None;
            self.guard_chat_editor();
            return;
        }
        if self.loading.is_none()
            && matches!(self.chat.signal, Some(Signal::Center | Signal::Tab(_)))
        {
            if self.chat.pending.is_some() {
                self.chat
                    .finish(Err("已切换页面，上一条请求已取消。".into()));
            }
            self.chat.steps = None;
        }
        if self.chat.pending.is_none()
            && self
                .chat
                .steps
                .as_ref()
                .is_some_and(|s| s.scope != self.scope())
        {
            self.chat.steps = None;
        }
        if let Some(p) = self.chat.pending.take() {
            // The next confirmation was not visible while this turn was pending.
            self.chat.signal = None;
            let ans = self.poll_chat(ctx, p);
            if self.chat.pending.is_none() {
                self.complete_turn(ans);
                self.guard_chat_editor();
                ctx.request_repaint()
            }
        }
        if self.loading.is_some() || self.workspace.saving() {
            self.chat.signal = None;
            return;
        }
        if let Some(signal) = self.chat.signal.take() {
            match signal {
                Signal::Send(source, text) if source == self.scope() => self.submit(ctx, text),
                Signal::Draft(source) if source == self.scope() && self.chat.pending.is_none() => {
                    let text = std::mem::take(&mut self.chat.draft);
                    self.submit(ctx, text);
                }
                Signal::Draft(_) | Signal::Send(..) => {}
                Signal::Next => self.send_turn(ctx, "下一步".into(), true),
                Signal::Tab(n) => {
                    self.open_tab(n);
                    self.chat.open = false;
                }
                Signal::Center => self.launch(Tool::Agent),
            }
            ctx.request_repaint();
        }
    }
}
