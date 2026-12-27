//! Search commands and locally indexed projects without touching design files.
use super::*;
#[derive(Default)]
pub(super) struct Switcher {
    active: bool,
    query: String,
    index: usize,
    focus: bool,
    preedit: Option<String>,
}
fn actions(items: &[Project], query: &str) -> Vec<(String, String, Command)> {
    let mut list: Vec<(String, String, Command)> = vec![
        ("工作台".into(), "Home".into(), Command::Home),
        ("打开工程…".into(), "Open · Ctrl O".into(), Command::Pick),
        ("打开数据库".into(), "Open DB".into(), Command::BrowseDb),
        ("示例工程".into(), "Example".into(), Command::Sample),
    ];
    for (tool, title, hint, _, _) in TOOLS {
        list.push((title.into(), hint.into(), Command::Launch(tool)));
    }
    for (tool, title, hint) in [
        (Tool::Flow, "运行流程", "Run flow"),
        (Tool::RtlFlow, "RTL 验证流程", "RTL verification"),
        (Tool::Closure, "自动修复与收敛", "Closure / ECO"),
        (Tool::Db, "设计数据库", "Design DB"),
        (Tool::Netlist, "网表实现", "Netlist"),
        (Tool::Row, "单元行", "Row"),
        (Tool::Assistant, "AI 讨论", "AI"),
    ] {
        list.push((title.into(), hint.into(), Command::Launch(tool)));
    }
    list.push((
        "切换主题".into(),
        "Light / Dark".into(),
        Command::ToggleTheme,
    ));
    for (i, p) in items.iter().enumerate() {
        list.push((
            p.title.clone(),
            "选择工程".into(),
            Command::Recent(i, false),
        ));
    }
    let q = query.trim().to_lowercase();
    list.retain(|(title, hint, _)| {
        q.split_whitespace()
            .all(|s| title.to_lowercase().contains(s) || hint.to_lowercase().contains(s))
    });
    list
}
impl Switcher {
    pub(super) fn visible(&self) -> bool {
        self.active
    }
    pub(super) fn open(&mut self) {
        self.query.clear();
        self.index = 0;
        self.active = true;
        self.focus = true;
        self.preedit = None;
    }

    fn field_id() -> egui::Id {
        egui::Id::new("studio.switcher.query")
    }
    pub(super) fn claim_input(&self, ctx: &Context) {
        if self.focus && ctx.input(|i| i.focused) {
            ctx.memory_mut(|m| m.request_focus(Self::field_id()));
        }
    }
    fn navigation(&mut self, ui: &Ui, id: egui::Id) -> (bool, bool, bool) {
        use egui::{Event, Key, Modifiers};
        let ctx = ui.ctx();
        // egui releases the field at the start of an Escape frame.
        let cancel = self.preedit.is_some()
            && ctx.memory(|m| m.had_focus_last_frame(id))
            && ctx.input(|i| i.focused && i.key_pressed(Key::Escape));
        if cancel {
            ctx.memory_mut(|m| m.request_focus(id));
            self.preedit = None;
        }
        let focused = ctx.input(|i| i.focused) && ctx.memory(|m| m.has_focus(id));
        let guarded = chat::ime_input(&mut self.preedit, ui, focused) || cancel;
        if self.focus && focused {
            egui::text_edit::TextEditState::default().store(ctx, id);
        }
        ctx.input_mut(|input| {
            // egui disables widgets during initial modal sizing. Capture the
            // opening paste just once instead of sending it to the page below.
            if self.focus && focused {
                input.events.retain(|event| {
                    if let Event::Paste(t) | Event::Text(t) = event {
                        self.query.extend(
                            t.chars()
                                .take(4096usize.saturating_sub(self.query.chars().count())),
                        );
                        false
                    } else {
                        true
                    }
                });
            }
            let (mut up, mut down, mut enter) = (false, false, false);
            input.events.retain(|event| {
                let Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                else {
                    return true;
                };
                if guarded && *key == Key::Escape {
                    return false;
                }
                if !matches!(key, Key::ArrowUp | Key::ArrowDown | Key::Enter) {
                    return true;
                }
                if focused && !self.focus && !guarded && modifiers.matches_exact(Modifiers::NONE) {
                    match key {
                        Key::ArrowUp => up = true,
                        Key::ArrowDown => down = true,
                        Key::Enter => enter |= !repeat,
                        _ => unreachable!(),
                    }
                }
                false
            });
            (up, down, enter)
        })
    }

    pub(super) fn show(&mut self, ctx: &Context, items: &[Project], cmd: &mut Option<Command>) {
        if !self.active {
            return;
        }
        let modal = egui::Modal::new("studio.switcher".into()).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 64.).clamp(290., 540.));
            let p = palette(ui);
            let id = Self::field_id();
            let (up, down, enter) = self.navigation(ui, id);
            let mut reset_scroll = self.focus;
            ui.horizontal(|ui| {
                chrome::search_icon(ui);
                let mut marked = chat::marked_text(&self.query, self.preedit.as_deref(), ui, id);
                let buffer = marked.as_mut().map_or(&mut self.query, |p| &mut p.buffer);
                let r = ui.add(
                    egui::TextEdit::singleline(buffer)
                        .char_limit(4096)
                        .id(id)
                        .hint_text("输入工具名称、英文缩写或工程名")
                        .desired_width(ui.available_width() - 52.),
                );
                if let Some(marked) = marked {
                    marked.original.store(ctx, id);
                }
                if self.focus {
                    r.request_focus();
                    self.focus = false;
                }
                if r.changed() {
                    reset_scroll = true;
                    self.index = 0;
                }
                if ui.small_button("Esc").clicked() {
                    self.active = false;
                }
            });
            ui.separator();
            let list = actions(items, &self.query);
            let max = list.len().saturating_sub(1);
            self.index = self.index.min(max);
            if up {
                self.index = self.index.checked_sub(1).unwrap_or(max);
            }
            if down {
                self.index = if self.index == max { 0 } else { self.index + 1 };
            }
            if list.is_empty() {
                ui.colored_label(p.muted, "没有匹配的工具或工程");
            }
            let scroll = ScrollArea::vertical();
            let scroll = if reset_scroll {
                scroll.vertical_scroll_offset(0.)
            } else {
                scroll
            };
            scroll
                .max_height((ctx.screen_rect().height() * 0.5).min(340.))
                .show(ui, |ui| {
                    for (i, (title, hint, action)) in list.into_iter().enumerate() {
                        let chosen = i == self.index;
                        let (rect, r) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 29.), Sense::click());
                        if chosen || r.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                3,
                                if chosen { p.selected } else { p.hover },
                            );
                        }
                        ui.painter()
                            .with_clip_rect(
                                rect.intersect(ui.clip_rect())
                                    .with_max_x(rect.right() - 155.),
                            )
                            .text(
                                rect.left_center() + vec2(9., 0.),
                                Align2::LEFT_CENTER,
                                title,
                                FontId::proportional(14.),
                                if chosen { p.accent } else { p.text },
                            );
                        ui.painter().text(
                            rect.right_center() - vec2(12., 0.),
                            Align2::RIGHT_CENTER,
                            hint,
                            FontId::proportional(12.),
                            p.muted,
                        );
                        if chosen && (up || down || reset_scroll) {
                            r.scroll_to_me(None);
                        }
                        if (chosen && enter) || r.clicked() {
                            *cmd = Some(action);
                            self.active = false;
                        }
                    }
                });
        });
        if modal.should_close() {
            self.active = false;
        }
    }
}
#[test]
fn commands_are_searchable_by_domain_and_project() {
    let items = [Project {
        id: "x".into(),
        title: "Digital A".into(),
        ..Default::default()
    }];
    assert!(matches!(
        actions(&items, "digital a")[0].2,
        Command::Recent(0, false)
    ));
    assert!(matches!(
        actions(&[], "lvs")[0].2,
        Command::Launch(Tool::Verify)
    ));
    assert!(actions(&[], "does not exist").is_empty());
}

#[cfg(test)]
mod focus {
    use super::*;
    use egui::{Event, ImeEvent, Key, Modifiers, RawInput};

    fn press(key: Key, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame(
        ctx: &Context,
        switcher: &mut Switcher,
        focused: bool,
        events: Vec<Event>,
    ) -> Option<Command> {
        let mut cmd = None;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(940., 600.),
                )),
                events,
                focused,
                ..Default::default()
            },
            |c| switcher.show(c, &[], &mut cmd),
        );
        cmd
    }

    fn opened() -> (Context, Switcher) {
        let ctx = Context::default();
        let mut s = Switcher::default();
        s.open();
        for _ in 0..2 {
            assert!(frame(&ctx, &mut s, true, vec![]).is_none());
        }
        (ctx, s)
    }

    #[test]
    fn focus_boundary_switcher_candidate_arrows_do_not_change_selection() {
        let (ctx, mut s) = opened();
        frame(&ctx, &mut s, true, vec![Event::Ime(ImeEvent::Enabled)]);
        frame(&ctx, &mut s, true, vec![press(Key::ArrowDown, false)]);
        assert!(s.visible() && s.index == 0);
        frame(&ctx, &mut s, true, vec![press(Key::ArrowUp, false)]);
        assert!(s.visible() && s.index == 0);
        frame(&ctx, &mut s, true, vec![Event::Ime(ImeEvent::Disabled)]);
        frame(&ctx, &mut s, true, vec![press(Key::ArrowDown, false)]);
        assert_eq!(s.index, 1);
    }

    #[test]
    fn focus_boundary_switcher_commit_then_separate_enter() {
        let (ctx, mut s) = opened();
        frame(
            &ctx,
            &mut s,
            true,
            vec![
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("yan".into())),
            ],
        );
        let command = frame(
            &ctx,
            &mut s,
            true,
            vec![
                Event::Ime(ImeEvent::Commit("验证管理器".into())),
                press(Key::Enter, false),
                Event::Ime(ImeEvent::Disabled),
            ],
        );
        assert!(command.is_none() && s.visible());
        assert_eq!(s.query, "验证管理器");
        frame(
            &ctx,
            &mut s,
            true,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(matches!(
            frame(&ctx, &mut s, true, vec![press(Key::Enter, false)]),
            Some(Command::Launch(Tool::Verify))
        ));
    }

    #[test]
    fn focus_boundary_switcher_repeat_and_unfocused_enter_cannot_launch() {
        for (focused, repeat) in [(true, true), (false, false)] {
            let (ctx, mut s) = opened();
            if repeat {
                // egui recomputes repeat from the keys held across frames.
                let mut first = press(Key::Enter, false);
                if let Event::Key { modifiers, .. } = &mut first {
                    *modifiers = Modifiers::SHIFT;
                }
                assert!(frame(&ctx, &mut s, true, vec![first]).is_none());
            }
            let command = frame(&ctx, &mut s, focused, vec![press(Key::Enter, repeat)]);
            assert!(s.visible() && command.is_none(), "{focused} {repeat}");
        }
    }

    #[test]
    fn focus_boundary_switcher_enter_before_preedit_cannot_open_home() {
        let (ctx, mut s) = opened();
        let command = frame(
            &ctx,
            &mut s,
            true,
            vec![Event::Ime(ImeEvent::Enabled), press(Key::Enter, false)],
        );
        assert!(s.visible() && command.is_none());
        for modifiers in [Modifiers::COMMAND, Modifiers::SHIFT] {
            let (ctx, mut s) = opened();
            let mut input = press(Key::Enter, false);
            if let Event::Key { modifiers: m, .. } = &mut input {
                *m = modifiers;
            }
            assert!(frame(&ctx, &mut s, true, vec![input]).is_none() && s.visible());
        }
    }

    #[test]
    fn focus_boundary_switcher_escape_dismisses_candidate_before_modal() {
        let (ctx, mut s) = opened();
        frame(
            &ctx,
            &mut s,
            true,
            vec![
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("yan".into())),
            ],
        );
        let mut released = press(Key::Escape, false);
        if let Event::Key { pressed, .. } = &mut released {
            *pressed = false;
        }
        let command = frame(
            &ctx,
            &mut s,
            true,
            vec![press(Key::Escape, false), released],
        );
        assert!(s.visible() && command.is_none());
        frame(&ctx, &mut s, true, vec![Event::Ime(ImeEvent::Disabled)]);
        assert_eq!(s.query, "");
        frame(&ctx, &mut s, true, vec![press(Key::Escape, false)]);
        assert!(!s.visible());
    }

    #[test]
    fn focus_boundary_palette_cancel_restores_selected_query_and_ignores_late_commit() {
        let (ctx, mut s) = opened();
        frame(&ctx, &mut s, true, vec![Event::Text("RTL".into())]);
        let mut all = press(Key::A, false);
        if let Event::Key { modifiers, .. } = &mut all {
            *modifiers = Modifiers::COMMAND;
        }
        frame(&ctx, &mut s, true, vec![all]);
        frame(
            &ctx,
            &mut s,
            true,
            vec![
                Event::Ime(ImeEvent::Enabled),
                Event::Ime(ImeEvent::Preedit("yan".into())),
            ],
        );
        assert_eq!(s.query, "RTL");
        frame(&ctx, &mut s, true, vec![Event::Ime(ImeEvent::Disabled)]);
        frame(
            &ctx,
            &mut s,
            true,
            vec![Event::Ime(ImeEvent::Commit("验".into()))],
        );
        assert!(s.visible());
        assert_eq!(s.query, "RTL");
        frame(&ctx, &mut s, true, vec![Event::Text("时序".into())]);
        assert_eq!(s.query, "时序");
    }
}
