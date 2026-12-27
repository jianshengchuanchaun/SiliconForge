use super::*;
use crate::theme::{self, palette};
use egui::{
    Align, Button, Frame, Key, Label, Layout, RichText, ScrollArea, Sense, Stroke, Ui, vec2,
};

pub(crate) fn chat_button(ui: &mut Ui, active: bool, wide: bool) -> bool {
    let size = vec2(if wide { 82. } else { 32. }, 28.);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let p = palette(ui);
    let c = if active {
        theme::active_ink(ui)
    } else {
        p.text
    };
    if active || r.hovered() || r.has_focus() {
        ui.painter().rect_filled(
            rect,
            7,
            if active {
                theme::active_fill(ui)
            } else {
                p.hover
            },
        );
    }
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect,
            7,
            Stroke::new(1.0_f32, p.muted),
            egui::StrokeKind::Inside,
        );
    }
    let pos = rect.left_center() + vec2(16., 0.);
    icons::draw(ui.painter(), pos, Tool::Agent, c);
    if wide {
        ui.painter().text(
            pos + vec2(14., 0.),
            egui::Align2::LEFT_CENTER,
            "Agent",
            egui::FontId::proportional(14.),
            p.text,
        );
    }
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            active,
            "Agent 对话",
        )
    });
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("打开或收起 Agent 对话    Ctrl + J")
        .clicked()
}
impl Chat {
    pub(super) fn input_id(&self) -> egui::Id {
        egui::Id::new(("agent.input", self.epoch))
    }

    pub(in crate::studio) fn blur(&mut self, ctx: &Context) {
        self.preedit = None;
        self.focus = false;
        ctx.memory_mut(|m| m.surrender_focus(self.input_id()));
    }
}

// The layout editor can have three independent right-hand tools. Remember the
// active tab only while compact, leaving all three underlying sessions alive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dock {
    Chat,
    Discuss,
    Markers,
}

#[derive(Clone, Copy, Default)]
struct Docks {
    shown: Option<Dock>,
    open: [bool; 3],
}

impl Docks {
    fn id() -> egui::Id {
        egui::Id::new("editor.docks")
    }
    fn previous(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp(Self::id())).unwrap_or_default()
    }
    fn chat_behind(self) -> bool {
        self.shown.is_some_and(|d| d != Dock::Chat)
    }
}

// The last batch of events from a closed or inactive field must not become
// shortcuts or edits in the underlying window. Keep releases and window events.
fn discard_edits(ctx: &Context) {
    use egui::Event;
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(
                e,
                Event::Ime(_)
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Copy
                    | Event::Cut
                    | Event::Key { pressed: true, .. }
            )
        })
    });
}

impl Studio {
    fn toggle_dock(&mut self, ctx: &Context) {
        if self.chat_center()
            || (self.screen == Screen::Editor
                && self.chat.open
                && Docks::previous(ctx).chat_behind())
        {
            self.chat.focus = true;
        } else {
            self.chat.toggle();
        }
        if self.chat.focus {
            // Transfer ownership before shortcuts and TextEdits see this frame's
            // paste, first character or candidate, including the Ctrl+J frame.
            ctx.memory_mut(|m| m.request_focus(self.chat.input_id()));
            // Opening the conversation is not confirmation of an old draft.
            ctx.input_mut(|i| take_key(i, Key::Enter, egui::Modifiers::NONE));
        } else {
            self.chat.blur(ctx);
            discard_edits(ctx);
        }
    }

    pub(in crate::studio) fn chat_keys(&mut self, ctx: &Context, modal: bool) {
        self.chat_bind();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("sf.chat.typing"), false));
        ctx.data_mut(|d| d.remove::<egui::Rect>(egui::Id::new("sf.chat.bounds")));
        if !ctx.input(|i| i.focused) {
            self.chat.preedit = None;
            discard_edits(ctx);
        }
        if modal {
            return;
        }
        let id = self.chat.input_id();
        if (self.chat.open || self.chat_center())
            && ctx.memory(|m| m.had_focus_last_frame(id))
            && ctx.input_mut(|i| take_key(i, Key::Escape, egui::Modifiers::NONE))
        {
            // egui drops focus on Esc before widgets run. The first Esc belongs
            // to the candidate, the next to the editor, never both at once.
            self.chat.focus = false;
            if self.chat.preedit.take().is_some() {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        if self.loading.is_none()
            && !self.workspace.saving()
            && !self.app.layer_popup
            && ctx.input_mut(|i| take_key(i, Key::J, egui::Modifiers::COMMAND))
        {
            self.toggle_dock(ctx);
        }
        let active = self.chat.open
            && (self.screen != Screen::Editor
                || !Docks::previous(ctx).chat_behind()
                || self.chat.focus);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("sf.chat.open"), active));
    }

    pub(in crate::studio) fn editor_panels(&mut self, ctx: &Context) {
        self.chat_keys(ctx, false);
        self.app.editor_header(ctx);
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("sf.chat.toggle")))
            .unwrap_or(false)
            && !self.app.manual_document_change
            && self.loading.is_none()
        {
            self.toggle_dock(ctx);
            ctx.request_repaint();
        }
        let open = [
            self.chat.open && !self.app.manual_document_change && self.loading.is_none(),
            self.app.assistant.open,
            self.app.review.locator.visible() && !self.app.review.open,
        ];
        let old = Docks::previous(ctx);
        let mut docks = Docks { open, shown: None };
        let required =
            320. + if open[0] {
                (ctx.screen_rect().width() * 0.29).clamp(302., 442.)
            } else {
                0.
            } + if open[1] { 480. } else { 0. }
                + if open[2] { 520. } else { 0. };
        if open.iter().filter(|&&b| b).count() > 1 && ctx.available_rect().width() < required {
            let tabs = [
                (Dock::Chat, "Agent 对话"),
                (Dock::Discuss, "AI 讨论"),
                (Dock::Markers, "DRC 定位"),
            ];
            let visible = || tabs.iter().enumerate().filter(|(i, _)| open[*i]);
            docks.shown = if open[0] && self.chat.focus {
                Some(Dock::Chat)
            } else {
                visible()
                    .find(|(i, _)| !old.open[*i])
                    .map(|(_, t)| t.0)
                    .or_else(|| old.shown.filter(|d| visible().any(|(_, t)| *d == t.0)))
                    .or_else(|| visible().next().map(|(_, t)| t.0))
            };
            egui::TopBottomPanel::top("editor.dock.tabs")
                .exact_height(32.)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        for (_, &(dock, label)) in visible() {
                            if theme::tab(ui, docks.shown == Some(dock), label).clicked() {
                                docks.shown = Some(dock);
                                if dock == Dock::Chat {
                                    self.chat.focus = true;
                                }
                            }
                        }
                    });
                });
        }
        ctx.data_mut(|d| d.insert_temp(Docks::id(), docks));
        if open[0] && !docks.chat_behind() {
            self.chat_side(ctx);
        } else if docks.chat_behind() {
            self.chat.blur(ctx);
        }
        self.guard_chat_editor();
        if docks.shown.is_none_or(|d| d == Dock::Markers) || self.app.review.open {
            self.app.marker_panel(ctx);
        } else {
            self.app.review.locator.tick(ctx);
        }
        if docks.shown.is_none_or(|d| d == Dock::Discuss) {
            self.app
                .assistant
                .show(ctx, self.app.editor.document(), &self.app.cell);
        } else {
            self.app.assistant.tick();
        }
    }

    pub(in crate::studio) fn chat_side(&mut self, ctx: &Context) {
        if self.chat_center() || !self.chat.open {
            return;
        }
        if self.loading.is_some() {
            return;
        }
        let w = ctx.screen_rect().width();
        let p = theme::tones(self.appearance.dark);
        let width = (w * 0.29)
            .clamp(302., 442.)
            .min((ctx.available_rect().width() - 320.).max(260.));
        egui::SidePanel::right("agent.conversation")
            .exact_width(width)
            .frame(
                Frame::NONE
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(13, 10)),
            )
            .show(ctx, |ui| {
                ui.set_clip_rect(ui.max_rect().expand(7.));
                self.chat_body(ui, false);
            });
        let mut bounds = ctx.available_rect();
        bounds.min.x = ctx.screen_rect().min.x;
        bounds.max.x -= 8.;
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("sf.chat.bounds"), bounds));
    }
    pub(in crate::studio) fn chat_main(&mut self, ui: &mut Ui, cmd: &mut Option<Command>) {
        let p = palette(ui);
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(34.);
            ui.spacing_mut().item_spacing.x = 15.;
            ui.label(RichText::new("Agent 中心").strong().size(17.));
            if ui.add(Button::new("打开工程…").frame(false)).clicked() {
                *cmd = Some(Command::Pick)
            }
            ui.separator();
            for (i, title) in ["连接管理", "任务编排", "运行记录"].iter().enumerate() {
                if ui
                    .add(Button::new(RichText::new(*title).color(p.muted)).frame(false))
                    .clicked()
                {
                    self.chat.signal = Some(Signal::Tab(i));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.chat.new_chat(ui, &mut self.tasks);
            });
        });
        ui.separator();
        let width = ui.available_width().min(782.);
        let side = ((ui.available_width() - width) * 0.5).round();
        let mut column = ui.available_rect_before_wrap().shrink2(vec2(0., 6.));
        column.min.x += side;
        column.max.x = column.min.x + width;
        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
            self.chat_body(ui, true);
        });
    }
    fn chat_body(&mut self, ui: &mut Ui, full: bool) {
        let scope = self.scope();
        let name = if self.detached_input().is_some() {
            "浮窗与工程不一致"
        } else {
            self.active
                .as_ref()
                .map_or("未选择工程", |p| p.title.as_str())
        };
        let p = palette(ui);
        let saving = self.workspace.saving() || self.loading.is_some();
        let managed = self.tasks.chat_model().is_some();
        let single_pin =
            scope == "layout" && self.app.probe.as_ref().is_some_and(|p| p.individual_pin());
        let chat = &mut self.chat;
        if !managed {
            chat.model = false
        }
        if !full {
            ui.horizontal(|ui| {
                ui.set_height(28.);
                ui.spacing_mut().item_spacing.x = 8.;
                let (r, _) = ui.allocate_exact_size(vec2(21., 22.), Sense::hover());
                icons::draw(ui.painter(), r.center(), Tool::Agent, theme::active_ink(ui));
                ui.label(RichText::new("Agent").strong().size(16.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if plain(ui, "×", "收起对话    Ctrl + J") {
                        chat.open = false;
                        ui.ctx().request_repaint()
                    }
                    chat.new_chat(ui, &mut self.tasks);
                    if plain(ui, "展开", "在 Agent 中心继续对话") {
                        chat.signal = Some(Signal::Center);
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(caption(scope)).size(13.).strong());
                ui.colored_label(p.muted, "/");
                ui.add(Label::new(RichText::new(name).color(p.muted).size(12.)).truncate())
                    .on_hover_text(name);
            });
            ui.add_space(4.);
            ui.separator();
        }
        let empty = chat.history.is_empty();
        let intro = full && empty;
        if intro {
            ui.add_space(((ui.available_height() - 320.) * 0.42).max(0.))
        }
        if intro {
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(32., 32.), Sense::hover());
                icons::mark(
                    ui.painter(),
                    r.center(),
                    p.accent,
                    if ui.visuals().dark_mode {
                        p.accent
                    } else {
                        theme::SHELL_PINK
                    },
                );
                ui.add_space(8.);
                ui.label(RichText::new("想在这个工程里做什么？").size(24.).strong());
                ui.add(Label::new(RichText::new(name).color(p.muted)).truncate());
                ui.add_space(19.);
            });
        } else {
            let reserve = if full {
                155.
            } else if empty {
                112.
            } else {
                145.
            };
            let h = (ui.available_height() - reserve).max(60.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), h),
                Layout::top_down(Align::Min),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt(("agent.log", full, chat.epoch))
                        .max_height(h)
                        .auto_shrink([false, false])
                        .stick_to_bottom(!empty)
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if empty {
                                ui.add_space(18.);
                                ui.label(RichText::new("可以从这里开始").color(p.muted));
                                ui.add_space(6.);
                                chat.starters(ui, scope, false);
                            }
                            for turn in &chat.history {
                                message(ui, turn, full)
                            }
                            chat.path_nodes(ui, scope);
                            if std::mem::take(&mut chat.scroll) {
                                ui.scroll_to_cursor(Some(Align::BOTTOM))
                            }
                        });
                },
            );
        }
        if let Some(steps) = &chat.steps
            && chat.pending.is_none()
        {
            ui.horizontal(|ui| {
                ui.set_height(26.);
                ui.spacing_mut().item_spacing.x = 8.;
                let label = format!("下一步  {}/{}", steps.next + 1, steps.items.len());
                if ui.button(label).on_hover_text("确认并执行这一步").clicked() {
                    chat.signal = Some(Signal::Next);
                    chat.focus = true;
                }
                let next = &steps.items[steps.next];
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if plain(ui, "取消", "取消剩余步骤，保留已有结果") {
                        chat.signal = Some(Signal::Send(scope, "取消步骤".into()));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(RichText::new(next).size(12.5).color(p.muted)).truncate(),
                        )
                        .on_hover_text(next);
                    });
                });
            });
        } else if !empty {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                if chat.pending.is_some() {
                    if plain(
                        ui,
                        "取消等待",
                        "忽略本轮结果并取消后续步骤，不停止已提交的任务",
                    ) {
                        chat.finish(Err("已取消等待，不再执行后续操作。".into()));
                    }
                } else {
                    let options = match (scope, chat.path.as_ref()) {
                        ("layout", Some(_)) if single_pin => {
                            ["恢复整条高亮", "查看路径节点", "定位路径终点"]
                        }
                        ("timing" | "agent", Some(path)) if path.hold => {
                            ["高亮这条路径", "预览多策略 ECO", "对比填充前后时序"]
                        }
                        ("timing" | "agent", Some(_)) => {
                            ["高亮这条路径", "查看最差 Hold 路径", "对比填充前后时序"]
                        }
                        ("layout", Some(path)) if path.hold => {
                            ["预览多策略 ECO", "查看路径节点", "定位路径终点"]
                        }
                        ("layout", Some(_)) => ["查看路径节点", "定位路径终点", "高亮这条路径"],
                        _ => examples(scope),
                    };
                    for q in options
                        .iter()
                        .filter(|q| chat.history.last().is_none_or(|t| t.question != **q))
                        .take(if full {
                            3
                        } else if scope == "verify" || ui.available_width() < 300. {
                            1
                        } else {
                            2
                        })
                    {
                        if plain(ui, q, "发送这条指令") {
                            chat.signal = Some(Signal::Send(scope, q.to_string()));
                        }
                    }
                }
            });
        }
        chat.composer(ui, full, managed, scope, saving);
        if intro {
            ui.add_space(12.);
            chat.starters(ui, scope, true);
        }
    }
}
fn plain(ui: &mut Ui, label: &str, hint: &str) -> bool {
    ui.add(
        Button::new(
            RichText::new(label)
                .color(palette(ui).muted)
                .size(if label == "×" { 19. } else { 12.5 }),
        )
        .frame(false),
    )
    .on_hover_text(hint)
    .clicked()
}
// Match the key event itself. A user may release Shift in the same frame
// as Enter, and committing IME candidates can span several input frames.
fn take_key(input: &mut egui::InputState, key: Key, expected: egui::Modifiers) -> bool {
    let mut pressed = false;
    input.events.retain(|event| {
        if let egui::Event::Key {
            key: k,
            pressed: true,
            modifiers,
            repeat,
            ..
        } = event
            && *k == key
            && modifiers.matches_exact(expected)
        {
            pressed |= !repeat;
            false
        } else {
            true
        }
    });
    pressed
}

// A frame can end one candidate and start the next. Keep the marked text
// separate so a cancelled candidate never reaches the draft or undo stack.
pub(in crate::studio) struct MarkedText {
    pub(in crate::studio) buffer: String,
    pub(in crate::studio) original: egui::text_edit::TextEditState,
}
impl MarkedText {
    fn show(ctx: &Context, id: egui::Id, draft: &str, candidate: &str) -> Self {
        use egui::{
            TextBuffer,
            text::{CCursor, CCursorRange},
        };
        let original = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let mut buffer = draft.to_owned();
        let start = original.cursor.char_range().map_or_else(
            || CCursor::new(draft.chars().count()),
            |range| buffer.delete_selected_ccursor_range(range.sorted()),
        );
        let mut end = start;
        buffer.insert_text_at(&mut end, candidate, 4096);
        let mut state = egui::text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::two(start, end)));
        state.store(ctx, id);
        Self { buffer, original }
    }
}

// Only the focused input field may accept the end of an IME session.
// Translate confirmed text into ordinary edits at the original selection.
pub(in crate::studio) fn ime_input(preedit: &mut Option<String>, ui: &Ui, focused: bool) -> bool {
    use egui::{Event, ImeEvent};
    if !focused || !ui.input(|i| i.focused) {
        *preedit = None;
        return false;
    }
    let mut guard = preedit.is_some();
    ui.input_mut(|i| {
        guard |= i.events.iter().any(|e| matches!(e, Event::Ime(_)));
        if !guard {
            return;
        }
        i.events.retain_mut(|event| {
            // The native IME uses these keys for the candidate, including
            // the frame which clears the final letter of a preedit.
            let Event::Ime(ime) = event else {
                return !matches!(
                    event,
                    Event::Key {
                        key: Key::Enter
                            | Key::Backspace
                            | Key::Delete
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::ArrowLeft
                            | Key::ArrowRight,
                        pressed: true,
                        ..
                    }
                );
            };
            match ime {
                ImeEvent::Enabled => {
                    preedit.get_or_insert_with(String::new);
                }
                ImeEvent::Preedit(text) => *preedit = Some(std::mem::take(text)),
                ImeEvent::Disabled => *preedit = None,
                ImeEvent::Commit(text) => {
                    if preedit.take().is_some() && !text.is_empty() && text != "\n" && text != "\r"
                    {
                        *event = Event::Text(std::mem::take(text));
                        return true;
                    }
                }
            }
            false
        });
    });
    guard
}
pub(in crate::studio) fn marked_text(
    draft: &str,
    preedit: Option<&str>,
    ui: &Ui,
    id: egui::Id,
) -> Option<MarkedText> {
    let candidate = preedit.filter(|s| !s.is_empty())?;
    // Let any committed text in this frame reach the real editor first.
    if ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut
            )
        })
    }) {
        ui.ctx().request_repaint();
        return None;
    }
    Some(MarkedText::show(ui.ctx(), id, draft, candidate))
}

impl Chat {
    // Only a verified STA selection can populate this menu. Button events
    // dispatch the displayed ordinal through the same checks as typed commands.
    fn path_nodes(&mut self, ui: &mut Ui, scope: &'static str) {
        let (Some(page), Some(path)) = (self.node_page.as_mut(), self.path.as_ref()) else {
            return;
        };
        if self.pending.is_some() || self.steps.is_some() {
            return;
        }
        const PAGE: usize = 8;
        let pages = path.nodes.len().div_ceil(PAGE);
        let p = palette(ui);
        let offset = *page * PAGE;
        ui.spacing_mut().item_spacing.y = 1.;
        for (i, (id, net)) in path.nodes.iter().enumerate().skip(offset).take(PAGE) {
            let number = i + 1;
            let name = id.strip_prefix("pin:").unwrap_or(id);
            let row = RichText::new(format!("{number:02}   {name}   ·   {net}"))
                .monospace()
                .size(12.)
                .color(p.text);
            let button = Button::new(row)
                .min_size(vec2(ui.available_width(), 23.))
                .stroke(Stroke::NONE)
                .fill(if i.is_multiple_of(2) { p.raised } else { p.bg })
                .truncate();
            if ui
                .push_id(
                    (
                        path.timing_sha256.as_str(),
                        path.corner.as_str(),
                        path.hold,
                        i,
                    ),
                    |ui| {
                        ui.add(button)
                            .on_hover_text(format!("{id}\nnet:{net}\n点击在版图上高亮"))
                            .clicked()
                    },
                )
                .inner
            {
                self.signal = Some(Signal::Send(scope, format!("定位第 {number} 个节点")));
            }
        }
        ui.add_space(4.);
        if pages > 1 {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(*page > 0, Button::new("上一页").small())
                    .clicked()
                {
                    *page -= 1;
                    self.scroll = true;
                }
                ui.small(format!("{} / {pages}", *page + 1));
                if ui
                    .add_enabled(*page + 1 < pages, Button::new("下一页").small())
                    .clicked()
                {
                    *page += 1;
                    self.scroll = true;
                }
            });
        }
    }

    fn new_chat(&mut self, ui: &mut Ui, tasks: &mut automation::Automation) {
        if plain(
            ui,
            "＋ 新对话",
            "清空对话和未提交的计划预览，保留表单和任务记录",
        ) {
            tasks.chat_discard_preview();
            self.clear()
        }
    }
    fn starters(&mut self, ui: &mut Ui, scope: &'static str, full: bool) {
        let choices = examples(scope);
        let mut offer = |ui: &mut Ui, q: &str| {
            let p = palette(ui);
            let b = Button::new(RichText::new(q).size(13.5).color(p.text))
                .corner_radius(8)
                .stroke(Stroke::new(1.0_f32, p.border))
                .fill(p.bg)
                .min_size(vec2(if full { 0. } else { ui.available_width() }, 33.));
            if ui.add(b).on_hover_text("发送这条指令").clicked() {
                self.signal = Some(Signal::Send(scope, q.to_owned()));
            }
        };
        if full {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(((ui.available_width() - 461.) * 0.5).max(0.));
                for q in choices {
                    offer(ui, q)
                }
                offer(ui, "从 RTL 到 GDS");
            });
        } else {
            for q in choices {
                offer(ui, q);
                ui.add_space(4.);
            }
        }
    }
    fn composer(
        &mut self,
        ui: &mut Ui,
        full: bool,
        managed: bool,
        scope: &'static str,
        saving: bool,
    ) {
        let p = palette(ui);
        let id = self.input_id();
        let focused = ui.input(|i| i.focused) && ui.memory(|m| m.has_focus(id));
        let busy = self.pending.is_some() || saving;
        let mut send = false;
        let width = ui.available_width();
        Frame::NONE
            .fill(p.bg)
            .stroke(Stroke::new(
                1.0_f32,
                if focused { p.muted } else { p.border },
            ))
            .corner_radius(14)
            .inner_margin(egui::Margin::symmetric(11, 9))
            .show(ui, |ui| {
                ui.set_width((width - 24.).max(140.));
                let key = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::Enter);
                let ime = ime_input(&mut self.preedit, ui, focused);
                let enter = focused
                    && !ime
                    && ui.input_mut(|i| take_key(i, Key::Enter, egui::Modifiers::NONE));
                let mut recalled = false;
                if focused
                    && !busy
                    && !ime
                    && self.draft.is_empty()
                    && let Some(previous) = self.history.last()
                    && ui.input_mut(|i| take_key(i, Key::ArrowUp, egui::Modifiers::NONE))
                {
                    recalled = true;
                    self.draft.clone_from(&previous.question);
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(self.draft.chars().count()),
                        )));
                    state.store(ui.ctx(), id);
                }
                let h = if full { 47. } else { 40. };
                ScrollArea::vertical()
                    .id_salt(("chat.edit", self.epoch))
                    .animated(false)
                    .min_scrolled_height(0.)
                    .max_height(h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut marked = marked_text(&self.draft, self.preedit.as_deref(), ui, id);
                        let buffer = marked.as_mut().map_or(&mut self.draft, |p| &mut p.buffer);
                        let editor = egui::TextEdit::multiline(buffer)
                            .frame(false)
                            .id(id)
                            .desired_rows(2)
                            .return_key(Some(key))
                            .char_limit(4096)
                            .hint_text(if saving {
                                "工程读写中，可以先编辑…"
                            } else if busy {
                                "等待本轮结果…"
                            } else {
                                "输入问题，或直接操作当前工具…"
                            })
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        if (recalled || ime)
                            && let Some(range) = editor.cursor_range
                        {
                            let cursor = editor
                                .galley
                                .pos_from_cursor(&range.primary)
                                .translate(editor.galley_pos.to_vec2());
                            ui.scroll_to_rect(cursor, None);
                        }
                        let response = editor.response;
                        if let Some(marked) = marked {
                            marked.original.store(ui.ctx(), id);
                        }
                        if response.lost_focus() {
                            self.preedit = None;
                        }
                        if std::mem::take(&mut self.focus) {
                            response.request_focus()
                        }
                        if response.has_focus() {
                            ui.ctx()
                                .data_mut(|d| d.insert_temp(egui::Id::new("sf.chat.typing"), true));
                        }
                    });
                ui.add_space(3.);
                ui.horizontal(|ui| {
                    ui.set_height(30.);
                    let model = if self.model {
                        "Qwen · 本机"
                    } else {
                        "本地 Agent"
                    };
                    ui.menu_button(model, |ui| {
                        if ui.selectable_label(!self.model, "本地 Agent").clicked() {
                            self.model = false;
                            self.focus = true;
                            ui.close_menu()
                        }
                        if ui
                            .add_enabled(
                                managed,
                                Button::new("本地 Agent ＋ Qwen").selected(self.model),
                            )
                            .on_disabled_hover_text("请先在连接管理中启动托管 GGUF 模型")
                            .on_hover_text("仅无法直接识别的问题交给本机托管模型，不传工程内容")
                            .clicked()
                        {
                            self.model = true;
                            self.focus = true;
                            ui.close_menu()
                        }
                        ui.separator();
                        for (n, label) in ["连接管理", "任务编排", "运行记录"].iter().enumerate()
                        {
                            if ui.button(*label).clicked() {
                                self.signal = Some(Signal::Tab(n));
                                ui.close_menu()
                            }
                        }
                    })
                    .response
                    .on_hover_text("选择本机对话方式或打开连接管理");
                    let length = self.draft.chars().count();
                    let too_long = length > 512;
                    if length >= 450 {
                        ui.label(
                            RichText::new(format!("{length}/512"))
                                .size(12.)
                                .color(if too_long { p.warn } else { p.muted }),
                        )
                        .on_hover_text("超过 512 字符无法发送，请拆分问题");
                    } else if width >= 292. {
                        ui.separator();
                        ui.label(
                            RichText::new(if full { "当前工程" } else { caption(scope) })
                                .size(12.)
                                .color(p.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let enabled = ui.input(|i| i.focused)
                            && !busy
                            && !ime
                            && !too_long
                            && !self.draft.trim().is_empty();
                        let (rect, r) = ui.allocate_exact_size(
                            vec2(30., 30.),
                            if enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        );
                        let c = rect.center();
                        ui.painter().circle_filled(
                            c,
                            14.,
                            if enabled {
                                if r.hovered() { p.text } else { p.accent }
                            } else {
                                p.selected
                            },
                        );
                        if r.has_focus() {
                            ui.painter()
                                .circle_stroke(c, 15., Stroke::new(1.0_f32, p.muted));
                        }
                        let pen = Stroke::new(1.8_f32, if enabled { p.on_accent } else { p.muted });
                        for a in [vec2(-5., -1.), vec2(5., -1.), vec2(0., 6.)] {
                            ui.painter().line_segment([c + a, c - vec2(0., 6.)], pen);
                        }
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "发送")
                        });
                        send = enabled
                            && (r
                                .on_hover_text("发送   Enter    /    换行   Shift + Enter")
                                .clicked()
                                || enter);
                        if full && width > 440. {
                            ui.label(
                                RichText::new(if too_long {
                                    "请拆分后发送"
                                } else if self.draft.is_empty() && !self.history.is_empty() {
                                    "↑ 编辑上一条"
                                } else {
                                    "Enter 发送"
                                })
                                .size(12.)
                                .color(if too_long {
                                    p.warn
                                } else {
                                    p.muted
                                }),
                            );
                        }
                    });
                });
            });
        if send {
            self.signal = Some(Signal::Draft(scope));
            self.focus = true;
        }
    }
}
fn message(ui: &mut Ui, t: &Turn, full: bool) {
    let p = palette(ui);
    let size = if full { 15. } else { 13.5 };
    ui.add_space(if full { 18. } else { 10. });
    let w = ui.available_width();
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        Frame::NONE
            .fill(if ui.visuals().dark_mode {
                p.raised
            } else {
                egui::Color32::from_rgb(242, 244, 245)
            })
            .inner_margin(egui::Margin::symmetric(12, 8))
            .corner_radius(12)
            .show(ui, |ui| {
                ui.set_max_width(w * 0.83 - 20.);
                let content = if let Some((n, total)) = t.step {
                    format!("{n}/{total}  {}", t.question)
                } else {
                    t.question.clone()
                };
                ui.add(Label::new(RichText::new(content).color(p.text).size(size)).wrap());
            });
    });
    ui.add_space(10.);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(24., 22.), Sense::hover());
        icons::mark(
            ui.painter(),
            r.center(),
            p.text,
            if ui.visuals().dark_mode {
                p.text
            } else {
                theme::SHELL_PINK
            },
        );
        ui.label(
            RichText::new(if t.model {
                "Qwen · 本机"
            } else {
                "SiliconForge"
            })
            .size(13.)
            .strong(),
        );
        ui.label(RichText::new(caption(t.source)).size(12.).color(p.muted));
    });
    if let Some(result) = &t.result {
        let (body, ink) = match result {
            Ok(s) => (s, p.text),
            Err(s) => (s, p.warn),
        };
        ui.add(
            Label::new(RichText::new(body).size(size).color(ink))
                .wrap()
                .selectable(true),
        );
    } else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.colored_label(
                p.muted,
                if t.model {
                    "正在本机分析…"
                } else {
                    "正在读取工程…"
                },
            );
        });
    }
    ui.add_space(10.);
}
