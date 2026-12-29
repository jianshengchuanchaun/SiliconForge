//! A draft-only Verilog editor. All cursor indices are Unicode character
//! offsets. Never reformat the source to add highlighting or line numbers.
use super::*;
use crate::theme::{self, color};
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use sf_physical::synthesis::{RtlDiagnostic, check_rtl};
use std::sync::Arc;

const INK: Color32 = Color32::from_rgb(231, 240, 249);
const PURPLE: Color32 = Color32::from_rgb(188, 164, 252);
const ERROR: Color32 = Color32::from_rgb(255, 146, 132);
const MAX_SECTIONS: usize = 32_768;
const MAX_OUTLINE: usize = 32;
type Outline = Vec<(String, usize, usize)>;

// Continue coloring incomplete drafts even after an error. Comments and
// strings are opaque, including quotes and comment markers inside them.
fn token(text: &str) -> (&str, Color32) {
    let bytes = text.as_bytes();
    if text.starts_with("//") {
        return (&text[..text.find('\n').unwrap_or(text.len())], MUTED);
    }
    if let Some(rest) = text.strip_prefix("/*") {
        return (
            &text[..rest.find("*/").map_or(text.len(), |n| n + 4)],
            MUTED,
        );
    }
    if bytes[0] == b'"' {
        let mut escaped = false;
        for (i, c) in text.char_indices().skip(1) {
            if !escaped && (c == '"' || c == '\n') {
                return (&text[..=i], WARN);
            }
            escaped = c == '\\' && !escaped;
        }
        return (text, WARN);
    }
    if bytes[0] == b'\\' {
        return (
            &text[..text.find(char::is_whitespace).unwrap_or(text.len())],
            INK,
        );
    }
    let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'\'');
    if word(bytes[0]) || bytes[0] == b'`' {
        let len = 1 + bytes[1..].iter().take_while(|&&b| word(b)).count();
        let s = &text[..len];
        let tone = match s {
            "module" | "endmodule" | "begin" | "end" | "if" | "else" | "case" | "casez"
            | "endcase" | "default" | "for" | "while" | "generate" | "endgenerate" | "function"
            | "endfunction" | "task" | "endtask" => PURPLE,
            "input" | "output" | "inout" | "wire" | "reg" | "logic" | "parameter"
            | "localparam" | "genvar" | "integer" | "int" | "signed" | "unsigned" => BLUE,
            "always" | "always_ff" | "always_comb" | "always_latch" | "initial" | "assign"
            | "posedge" | "negedge" | "or" => ACCENT,
            _ if matches!(bytes[0], b'0'..=b'9' | b'\'') => WARN,
            _ if matches!(bytes[0], b'`' | b'$') => PURPLE,
            _ => INK,
        };
        return (s, tone);
    }
    let end = text.char_indices().nth(1).map_or(text.len(), |(i, _)| i);
    (&text[..end], INK)
}

fn highlight(ui: &Ui, source: &str, font: &egui::FontId, outline: &mut Outline) -> LayoutJob {
    outline.clear();
    let mut job = LayoutJob::default();
    let mut rest = source;
    let mut module = false;
    let mut offset = 0;
    while !rest.is_empty() {
        if job.sections.len() == MAX_SECTIONS {
            job.append(rest, 0., TextFormat::simple(font.clone(), color(ui, INK)));
        }
        // Continue indexing declarations even after colors fall back to plain text.
        if job.sections.len() > MAX_SECTIONS && outline.len() >= MAX_OUTLINE {
            break;
        }
        let (s, tone) = token(rest);
        let length = s.chars().count();
        if outline.len() < MAX_OUTLINE && tone != MUTED && !s.trim().is_empty() {
            if module
                && tone == INK
                && s.len() <= 128
                && (s.as_bytes()[0].is_ascii_alphabetic() || s.starts_with('_'))
            {
                outline.push((s.into(), offset, offset + length));
            }
            module = s == "module";
        }
        offset += length;
        rest = &rest[s.len()..];
        if job.sections.len() > MAX_SECTIONS {
            continue;
        }
        let fg = color(ui, tone);
        if let Some(section) = job
            .sections
            .last_mut()
            .filter(|last| last.format.color == fg)
        {
            section.byte_range.end += s.len();
            job.text.push_str(s);
        } else {
            job.append(s, 0., TextFormat::simple(font.clone(), fg));
        }
    }
    if job.sections.is_empty() {
        job.append("", 0., TextFormat::simple(font.clone(), color(ui, INK)));
    }
    job
}

// Keep one exact source snapshot per open editor. The font atlas may reset
// between frames, so let egui cache the galley and cache only its layout job.
#[derive(Clone)]
struct Snapshot {
    layout: Arc<LayoutJob>,
    module_count: usize,
    dark: bool,
    check_after: f64,
    check: Option<Result<(), RtlDiagnostic>>,
}

impl Snapshot {
    fn new(ui: &Ui, source: &str, outline: &mut Outline, check_after: f64) -> Self {
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        Self {
            layout: Arc::new(highlight(ui, source, &font, outline)),
            module_count: outline.len(),
            dark: ui.visuals().dark_mode,
            check_after,
            check: None,
        }
    }

    fn status(&mut self, ui: &mut Ui, now: f64) -> Option<(usize, usize)> {
        if ui
            .button("检查语法")
            .on_hover_text("检查当前草稿的 Verilog 子集，不读取工艺库")
            .clicked()
            || (self.check.is_none() && now >= self.check_after)
        {
            self.check = Some(check_rtl(&self.layout.text));
        }
        match &self.check {
            None => {
                ui.ctx().request_repaint_after(Duration::from_secs_f64(
                    (self.check_after - now).max(0.),
                ));
                hint(ui, "正在编辑，停顿后自动检查…");
            }
            Some(Ok(())) => {
                ui.colored_label(theme::palette(ui).good, "语法通过  ·  Verilog 子集")
                    .on_hover_text("仅检查语法。位宽、驱动、层次和映射由综合继续检查。");
            }
            Some(Err(issue)) => {
                let title = format!("第 {} 行，第 {} 列", issue.line, issue.column);
                let go = ui
                    .add(
                        egui::Button::new(RichText::new(title).color(color(ui, ERROR)).underline())
                            .frame(false),
                    )
                    .on_hover_text("定位到首个语法问题或不支持的语法")
                    .clicked();
                ui.colored_label(color(ui, ERROR), diagnostic_text(&issue.message))
                    .on_hover_text(&issue.message);
                if go {
                    return Some(selection(&self.layout.text, issue));
                }
            }
        }
        None
    }
}

pub(super) fn diagnostic_text(message: &str) -> String {
    match message {
        "Unterminated RTL comment." => "块注释缺少 */".into(),
        "Expected a simple Verilog identifier" => "此处需要 Verilog 标识符".into(),
        "Expected expression" => "缺少表达式".into(),
        _ if message.starts_with("Expected '") => format!("此处需要 {}", &message[9..]),
        _ if message.starts_with("Unsupported RTL token") => "当前 Verilog 子集不支持此符号".into(),
        _ => message.into(),
    }
}

pub(super) fn selection(source: &str, issue: &RtlDiagnostic) -> (usize, usize) {
    let start = source[..issue.byte_offset].chars().count();
    let rest = &source[issue.byte_offset..];
    let len = rest
        .chars()
        .take(128)
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .count();
    (start, start + len.max(usize::from(!rest.is_empty())))
}

fn gutter(
    ui: &Ui,
    edit: &egui::text_edit::TextEditOutput,
    margin: egui::Margin,
    issue: Option<&RtlDiagnostic>,
) {
    let rows = &edit.galley.rows;
    let pos = edit.galley_pos;
    let clip = ui.clip_rect();
    let p = theme::palette(ui);
    // Keep the tint inside the editor border and away from the text caret.
    let rail = (edit.response.rect + margin)
        .shrink(1.)
        .with_max_x(pos.x - 8.);
    ui.painter().rect_filled(rail, 0, theme::tool_surface(ui));
    ui.painter().vline(
        rail.right(),
        rail.y_range(),
        egui::Stroke::new(1.0_f32, p.border),
    );
    let current = edit
        .cursor_range
        .filter(|_| {
            edit.response.has_focus()
                || ui.ctx().data(|d| {
                    d.get_temp::<egui::Rect>(egui::Id::new("sf.chat.bounds"))
                        .is_some()
                })
        })
        .map(|r| r.primary.rcursor.row);
    let first = rows.partition_point(|row| row.rect.bottom() + pos.y < clip.top());
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    for (idx, row) in rows.iter().enumerate().skip(first) {
        if row.rect.top() + pos.y > clip.bottom() {
            break;
        }
        let error = issue.filter(|e| e.line == idx + 1);
        let active = current == Some(idx);
        let fg = if error.is_some() {
            color(ui, ERROR)
        } else if active {
            p.text
        } else {
            p.muted
        };
        if active {
            let band = egui::Rect::from_x_y_ranges(
                rail.x_range(),
                row.rect.translate(pos.to_vec2()).y_range(),
            );
            ui.painter().rect_filled(band, 0, theme::active_fill(ui));
            ui.painter().vline(
                band.left() + 1.,
                band.y_range(),
                egui::Stroke::new(2.0_f32, theme::active_ink(ui)),
            );
        }
        ui.painter().text(
            egui::pos2(rail.right() - 7., pos.y + row.rect.center().y),
            egui::Align2::RIGHT_CENTER,
            idx + 1,
            font.clone(),
            fg,
        );
        if let Some(e) = error {
            let start = pos + egui::vec2(row.x_offset(e.column - 1), row.rect.bottom() - 1.);
            ui.painter().line_segment(
                [start, start + egui::vec2(font.size * 0.7, 0.)],
                egui::Stroke::new(2.0_f32, fg),
            );
        }
    }
}

fn module_links(ui: &mut Ui, form: &mut Controls) {
    let names = &form.rtl_index;
    ui.label(
        RichText::new("模块索引")
            .small()
            .color(theme::palette(ui).muted),
    );
    theme::count_badge(ui, names.len())
        .on_hover_text(format!("显示草稿中可定位的前 {MAX_OUTLINE} 个模块声明"));
    // A long outline must not displace the entire editing surface.
    if names.len() > 4 || names.iter().map(|(s, ..)| s.len()).sum::<usize>() > 56 {
        ui.menu_button("跳转模块…", |ui| {
            ui.set_width(280.);
            egui::ScrollArea::vertical()
                .max_height(240.)
                .show(ui, |ui| {
                    for (name, a, b) in names {
                        if ui
                            .add(egui::Button::new(RichText::new(name).monospace()).truncate())
                            .on_hover_text(name)
                            .clicked()
                        {
                            form.outline = Some((*a, *b));
                            ui.close_menu();
                        }
                    }
                });
        });
    } else {
        for (name, a, b) in names {
            if ui
                .link(RichText::new(name).monospace())
                .on_hover_text("定位到 module 声明")
                .clicked()
            {
                form.outline = Some((*a, *b));
            }
        }
    }
}

pub(super) fn editor(
    form: &mut Controls,
    ui: &mut Ui,
    file: &str,
    draft: &mut Draft,
    dirty: &mut bool,
) {
    let id = ui.id().with("rtl-syntax");
    let now = ui.input(|i| i.time);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut snapshot = ui
        .data(|data| data.get_temp::<Snapshot>(id))
        .filter(|s| {
            s.layout.text == draft.rtl
                && s.dark == ui.visuals().dark_mode
                && s.module_count == form.rtl_index.len()
                && s.layout.sections[0].format.font_id == font
        })
        .unwrap_or_else(|| Snapshot::new(ui, &draft.rtl, &mut form.rtl_index, now));

    ui.horizontal_wrapped(|ui| {
        let tab = ui
            .add(egui::Label::new(RichText::new(file).strong()).truncate())
            .on_hover_text(file);
        theme::active_line(ui, tab.rect.expand2(egui::vec2(0., 3.)));
        ui.add_space(6.);
        module_links(ui, form);
        ui.separator();
        if let Some(range) = snapshot.status(ui, now) {
            form.outline = Some(range);
        }
    });

    let height = (ui.available_height() - 44.).clamp(230., 1200.);
    let mut cursor = String::new();
    egui::ScrollArea::both()
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut layouter = |ui: &Ui, text: &str, _: f32| {
                if snapshot.layout.text != text {
                    snapshot = Snapshot::new(ui, text, &mut form.rtl_index, now + 0.35);
                }
                ui.fonts(|f| f.layout_job((*snapshot.layout).clone()))
            };
            let margin = egui::Margin {
                left: (font.size * 5.) as i8,
                ..egui::Margin::symmetric(5, 6)
            };
            let mut out = egui::TextEdit::multiline(&mut draft.rtl)
                .code_editor()
                .margin(margin)
                .layouter(&mut layouter)
                .desired_width(f32::INFINITY)
                .min_size(egui::vec2(0., height))
                .desired_rows(1)
                .char_limit(1 << 20)
                .show(ui);
            if out.response.changed() {
                *dirty = true;
                form.outline = None;
                ui.ctx().request_repaint();
            }
            let issue = snapshot
                .check
                .as_ref()
                .and_then(|check| check.as_ref().err());
            // TextEdit hides cursor_range on losing focus. Keep the location visible
            // while the operator types their next instruction in the chat dock.
            if out.cursor_range.is_none()
                && ui.ctx().data(|d| {
                    d.get_temp::<bool>(egui::Id::new("sf.chat.typing"))
                        .unwrap_or(false)
                })
            {
                out.cursor_range = out.state.cursor.range(&out.galley);
            }
            gutter(ui, &out, margin, issue);
            if let Some((a, b)) = form.outline.take() {
                let at = out.galley.from_ccursor(CCursor::new(a));
                let target = out
                    .galley
                    .pos_from_cursor(&at)
                    .translate(out.galley_pos.to_vec2());
                out.state
                    .cursor
                    .set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
                out.state.store(ui.ctx(), out.response.id);
                if !ui.ctx().data(|d| {
                    d.get_temp::<bool>(egui::Id::new("sf.chat.typing"))
                        .unwrap_or(false)
                }) {
                    out.response.request_focus();
                }
                ui.scroll_to_rect(target, Some(egui::Align::Center));
            }
            if let Some(range) = out.cursor_range {
                let at = range.primary.rcursor;
                cursor = format!("    ·    第 {} 行，第 {} 列", at.row + 1, at.column + 1);
            }
        });
    if snapshot.layout.sections.len() > MAX_SECTIONS {
        hint(
            ui,
            "高亮片段达到上限，后续显示为纯文本。语法检查仍覆盖整个草稿。",
        );
    }
    hint(
        ui,
        format!(
            "Verilog · 草稿    ·    UTF-8    {} 字节{cursor}    ·    点击模块名或诊断行号定位",
            draft.rtl.len()
        ),
    );
    ui.data_mut(|data| data.insert_temp(id, snapshot));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtl_outline_keeps_short_links_and_bounds_large_indexes_in_both_themes() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            theme::Appearance::load(None, Some(dark)).configure(&ctx);
            for (n, menu) in [(1, false), (4, false), (5, true), (32, true)] {
                let mut form = Controls {
                    rtl_index: (0..n).map(|i| (format!("unit_{i}"), i, i + 1)).collect(),
                    ..Default::default()
                };
                let out = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(350.);
                        let strip = ui.horizontal_wrapped(|ui| module_links(ui, &mut form));
                        assert!(strip.response.rect.height() < 40.);
                    });
                });
                let shows = |s: &str| {
                    out.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == s)
                    })
                };
                assert_eq!(shows("跳转模块…"), menu);
                assert_eq!(shows("unit_0"), !menu);
                assert!(form.outline.is_none());
            }
        }
    }

    #[test]
    fn rtl_highlight_preserves_unicode_draft_and_module_locations_in_both_themes() {
        let ctx = egui::Context::default();
        let source = "// 测试 module fake;\nmodule /* 名 */ top; \"// module nope\" endmodule\nmodule next; endmodule";
        let mut colors = vec![];
        for theme in [egui::Visuals::dark(), egui::Visuals::light()] {
            ctx.set_visuals(theme);
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut outline = vec![];
                    let snap = Snapshot::new(ui, source, &mut outline, 0.);
                    assert_eq!(snap.layout.text, source);
                    assert_eq!(outline.len(), 2);
                    for (name, start, end) in outline {
                        assert_eq!(
                            source
                                .chars()
                                .skip(start)
                                .take(end - start)
                                .collect::<String>(),
                            name
                        );
                        assert!(matches!(name.as_str(), "top" | "next"));
                    }
                    let keyword = snap
                        .layout
                        .sections
                        .iter()
                        .find(|s| &source[s.byte_range.clone()] == "module")
                        .unwrap();
                    colors.push(keyword.format.color);
                    assert_ne!(keyword.format.color, color(ui, INK));
                    assert_ne!(keyword.format.color, color(ui, MUTED));
                });
            });
        }
        assert_ne!(colors.first(), colors.last());
        assert_eq!(token("8'h3f;"), ("8'h3f", WARN));
        assert_eq!(token("/* 未完成"), ("/* 未完成", MUTED));
    }

    #[test]
    fn rtl_large_draft_caps_colors_but_checks_and_indexes_the_tail() {
        let source = format!(
            "module top;\n{}endmodule\nmodule tail; wire y\nendmodule",
            (0..10_000)
                .map(|n| format!("wire n{n} = 1'b0; // 测试\n"))
                .collect::<String>()
        );
        let _ = egui::Context::default().run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut names = vec![];
                let snapshot = Snapshot::new(ui, &source, &mut names, 0.);
                assert_eq!(snapshot.layout.text, source);
                assert_eq!(snapshot.layout.sections.len(), MAX_SECTIONS + 1);
                assert_eq!(names[1].0, "tail");
                let issue = check_rtl(&snapshot.layout.text).unwrap_err();
                assert_eq!((issue.line, issue.column), (10_004, 1));
            });
        });
    }

    #[test]
    fn rtl_errors_select_tokens_or_an_insertion_point_at_eof() {
        for (source, expected) in [
            ("// 中文\nmodule m; wire a\nendmodule", "endmodule"),
            ("module m; assign a = ; endmodule", ";"),
            ("module m;\n", ""),
            ("", ""),
        ] {
            let issue = check_rtl(source).unwrap_err();
            let (start, end) = selection(source, &issue);
            assert!(end <= source.chars().count());
            assert_eq!(
                source
                    .chars()
                    .skip(start)
                    .take(end - start)
                    .collect::<String>(),
                expected
            );
        }
    }

    #[test]
    fn rtl_clicks_diagnostic_then_edits_and_rechecks_actual_draft() {
        let ctx = egui::Context::default();
        let mut form = Controls::default();
        let mut draft = Draft {
            rtl: "// 模块\nmodule m; wire a\nendmodule".into(),
            ..Default::default()
        };
        let mut dirty = false;
        let mut frame = |time, events| {
            let input = egui::RawInput {
                time: Some(time),
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(670., 520.),
                )),
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor(&mut form, ui, "m.v", &mut draft, &mut dirty);
                });
            })
        };
        let out = frame(0., vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == "第 3 行，第 1 列" => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("diagnostic link");
        for (time, pressed) in [(0.01, true), (0.02, false)] {
            frame(
                time,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        let focus = ctx.memory(|m| m.focused()).expect("editor focused");
        let selected = egui::TextEdit::load_state(&ctx, focus)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        assert_eq!(
            selected.primary.index.abs_diff(selected.secondary.index),
            "endmodule".len()
        );
        frame(0.03, vec![egui::Event::Text("; endmodule".into())]);
        let out = frame(0.50, vec![]);
        assert!(out.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("语法通过"))
        ));
        assert!(dirty);
        assert_eq!(draft.rtl, "// 模块\nmodule m; wire a\n; endmodule");
    }
}
