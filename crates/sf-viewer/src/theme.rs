//! Studio colors are presentation only. The layer palette is owned by each document.
use eframe::egui::{self, Color32, Context, Theme, Ui};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Semantic UI colors. Document layer colors do not use these mappings.
#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub on_accent: Color32,
}
const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}
pub(crate) fn tones(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: hex(0x1e1e1e),
            panel: hex(0x252525),
            raised: hex(0x303030),
            hover: hex(0x373737),
            selected: hex(0x414141),
            border: hex(0x3b3b3b),
            text: hex(0xececec),
            muted: hex(0xb4b4b4),
            accent: hex(0xf2f2f2),
            good: hex(0xdadada),
            warn: hex(0xf1bd73),
            bad: hex(0xff948d),
            on_accent: hex(0x191919),
        }
    } else {
        Palette {
            bg: hex(0xffffff),
            panel: hex(0xf7f7f7),
            raised: hex(0xf4f4f4),
            hover: hex(0xeeeeee),
            selected: hex(0xe6e6e6),
            border: hex(0xe5e5e5),
            text: hex(0x252525),
            muted: hex(0x636363),
            accent: hex(0x191919),
            good: hex(0x3e3e3e),
            warn: hex(0x8a5208),
            bad: hex(0xae3037),
            on_accent: hex(0xffffff),
        }
    }
}
/// Only the light workbench surround has a subtle paper tint. Keep technical
/// colors, controls and the editor canvas independent of the application frame.
pub(crate) const SHELL_TOP: Color32 = hex(0xf4f9fa);
pub(crate) const SHELL_BASE: Color32 = hex(0xfaf9f3);
pub(crate) const SHELL_SELECTION: Color32 = hex(0xeaeded);
/// Large enough fills use the reference pink. Fine outlines require a
/// deeper shade to stay legible on both white and selected backgrounds.
pub(crate) const SHELL_PINK: Color32 = hex(0xec87bf);
pub(crate) const SHELL_INK: Color32 = hex(0xce5798);
/// Sage is reserved for collection sizes, never a check result or error count.
pub(crate) const COUNT_BG: Color32 = hex(0xd3dfd8);
pub(crate) const COUNT_TEXT: Color32 = hex(0x2c6732);
pub(crate) const SHELL_TEXT: Color32 = hex(0x444749);

pub(crate) fn palette(ui: &Ui) -> Palette {
    tones(ui.visuals().dark_mode)
}
/// Tool surfaces and interaction cues are independent of technical data.
pub(crate) fn tool_surface(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        palette(ui).panel
    } else {
        SHELL_TOP
    }
}
pub(crate) fn active_fill(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        palette(ui).selected
    } else {
        SHELL_SELECTION
    }
}
pub(crate) fn active_ink(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        palette(ui).accent
    } else {
        SHELL_INK
    }
}
pub(crate) fn active_line(ui: &Ui, rect: egui::Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 1.,
        egui::Stroke::new(2.0_f32, active_ink(ui)),
    );
}
pub(crate) fn tab(ui: &mut Ui, active: bool, title: impl Into<egui::WidgetText>) -> egui::Response {
    let r = ui.selectable_label(active, title);
    if active {
        active_line(ui, r.rect.shrink2(egui::vec2(5., 0.)));
    }
    r
}
pub(crate) fn count_badge(ui: &mut Ui, total: usize) -> egui::Response {
    let text = total.to_string();
    if ui.visuals().dark_mode {
        return ui.label(egui::RichText::new(text).size(14.).color(palette(ui).muted));
    }
    let font = egui::FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(text.clone(), font, COUNT_TEXT);
    let height = 24_f32.max(galley.size().y + 4.);
    let width = height.max(galley.size().x + 9.);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let paint = ui.painter();
    paint.rect_filled(rect, (height / 2.) as u8, COUNT_BG);
    paint.galley(rect.center() - galley.size() * 0.5, galley, COUNT_TEXT);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &text));
    response
}

/// Keep the saved geometry and collapse state under the original window ID.
pub(crate) fn tool_window<'a>(ctx: &Context, id: &str, title: &str) -> egui::Window<'a> {
    let style = ctx.style();
    let p = tones(style.visuals.dark_mode);
    let frame = egui::Frame::window(&style)
        .fill(p.bg)
        .inner_margin(egui::Margin::same(14));
    let window = egui::Window::new(egui::RichText::new(title).size(17.).strong().color(p.text))
        .id(egui::Id::new(id))
        .frame(frame);
    if let Some(rect) = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("sf.chat.bounds"))) {
        window
            .constrain_to(rect)
            .max_size((rect.size() - egui::vec2(34., 78.)).max(egui::vec2(180., 130.)))
            .hscroll(rect.width() < 715.)
    } else {
        window
    }
}
pub(crate) fn primary<'a>(ui: &Ui, label: &'a str) -> egui::Button<'a> {
    let p = palette(ui);
    egui::Button::new(egui::RichText::new(label).strong().color(p.on_accent))
        .fill(p.accent)
        .stroke(egui::Stroke::NONE)
        .corner_radius(6)
        .min_size(egui::vec2(0., 28.))
}
pub(crate) fn section(ui: &mut Ui, label: &str) {
    ui.label(
        egui::RichText::new(label)
            .size(13.)
            .strong()
            .color(palette(ui).text),
    );
}
fn style(dark: bool) -> egui::Style {
    use egui::{FontId, Stroke, TextStyle, vec2};
    let p = tones(dark);
    let mut s = egui::Style::default();
    s.text_styles
        .insert(TextStyle::Small, FontId::proportional(12.));
    s.text_styles
        .insert(TextStyle::Body, FontId::proportional(13.5));
    s.text_styles
        .insert(TextStyle::Button, FontId::proportional(13.));
    s.text_styles
        .insert(TextStyle::Heading, FontId::proportional(17.));
    s.text_styles
        .insert(TextStyle::Monospace, FontId::monospace(13.5));
    s.spacing.item_spacing = vec2(6., 4.);
    s.spacing.button_padding = vec2(9., 4.);
    s.spacing.interact_size.y = 25.;
    s.spacing.window_margin = egui::Margin::same(12);
    s.spacing.scroll.bar_width = 8.;
    s.spacing.scroll.floating_width = 3.;
    s.animation_time = 0.09;
    s.interaction.tooltip_delay = 0.6;
    s.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let v = &mut s.visuals;
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.extreme_bg_color = if dark { hex(0x191919) } else { p.bg };
    v.faint_bg_color = if dark { hex(0x282828) } else { hex(0xf7f7f7) };
    v.code_bg_color = p.raised;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.bad;
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_corner_radius = 8.into();
    v.menu_corner_radius = 6.into();
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    let w = &mut v.widgets;
    for (item, bg, fg, line) in [
        (&mut w.noninteractive, p.panel, p.text, p.border),
        (&mut w.inactive, p.raised, p.text, p.border),
        (
            &mut w.hovered,
            p.hover,
            p.text,
            if dark { hex(0x686868) } else { hex(0xb5b5b5) },
        ),
        (&mut w.active, p.selected, p.accent, p.accent),
        (&mut w.open, p.selected, p.accent, p.accent),
    ] {
        item.bg_fill = bg;
        item.weak_bg_fill = bg;
        item.fg_stroke = Stroke::new(1.25_f32, fg);
        item.bg_stroke = Stroke::new(1.0_f32, line);
        item.expansion = 0.;
        item.corner_radius = 5.into();
    }
    s
}

pub(crate) fn color(ui: &Ui, dark: Color32) -> Color32 {
    resolve(dark, ui.visuals().dark_mode)
}
pub(crate) fn layer(c: Color32, dark: bool) -> Color32 {
    // Only adapt the default swatches. Explicit user colors keep their exact RGBA.
    if dark || c.a() != 255 {
        return c;
    }
    const LIGHT: [[u8; 3]; crate::COLORS.len()] = [
        [0, 135, 116],
        [214, 74, 42],
        [30, 107, 197],
        [145, 76, 196],
        [188, 122, 8],
        [81, 102, 126],
        [0, 136, 167],
        [194, 54, 118],
        [92, 139, 39],
        [70, 70, 201],
    ];
    if let Some(i) = crate::COLORS
        .iter()
        .position(|rgb| rgb == &[c.r(), c.g(), c.b()])
    {
        let [r, g, b] = LIGHT[i];
        Color32::from_rgb(r, g, b)
    } else {
        c
    }
}

// Resolve older panel constants in both themes. Technical swatches and
// layout colors follow their own scale and never use this translation.
fn resolve(c: Color32, dark: bool) -> Color32 {
    let p = tones(dark);
    match c.to_array() {
        _ if c == crate::ACCENT => p.accent,
        [147, 164, 184, 255] => p.muted,
        [231, 240, 249, 255] => p.text,
        [24, 30, 41, 255] | [13, 20, 30, 255] => p.panel,
        [24, 35, 49, 255] | [21, 30, 43, 255] | [20, 32, 46, 255] => p.bg,
        [51, 66, 86, 255] | [47, 63, 81, 255] | [51, 66, 85, 255] | [44, 63, 82, 255] => p.border,
        [32, 48, 66, 255] => p.hover,
        [23, 64, 68, 255] | [22, 62, 66, 255] | [21, 53, 61, 255] => p.selected,
        _ if c == Color32::LIGHT_GREEN => p.good,
        _ if dark => c,
        _ => light(c),
    }
}
fn light(dark: Color32) -> Color32 {
    let (r, g, b) = match dark.to_array() {
        [11, 16, 24, _] => (249, 251, 253),
        [50, 79, 93, _] => (160, 160, 160),
        [123, 187, 255, _] | [113, 182, 252, _] => (22, 92, 173),
        [188, 164, 252, _] => (115, 69, 175),
        [255, 146, 132, _] | [255, 128, 128, _] => (180, 46, 51),
        [247, 194, 111, _] | [243, 191, 102, _] | [249, 193, 112, _] => (139, 79, 9),
        _ if dark == Color32::LIGHT_RED => (180, 46, 51),
        _ if dark == Color32::LIGHT_YELLOW => (139, 79, 9),
        _ if dark == Color32::LIGHT_BLUE => (22, 92, 173),
        _ => return dark,
    };
    Color32::from_rgb(r, g, b)
}
pub(crate) struct Appearance {
    pub(crate) dark: bool,
    path: Option<PathBuf>,
}
impl Appearance {
    pub(crate) fn tone(&self, c: Color32) -> Color32 {
        resolve(c, self.dark)
    }
    pub(crate) fn load(store: Option<&Path>, mode: Option<bool>) -> Self {
        let path = store.map(|s| s.join("appearance.txt"));
        let saved = path.as_ref().and_then(|p| {
            if p.is_symlink() || !p.is_file() || p.metadata().ok()?.len() > 16 {
                return None;
            }
            match fs::read_to_string(p).ok()?.trim() {
                "light" => Some(false),
                "dark" => Some(true),
                _ => None,
            }
        });
        Self {
            path,
            dark: mode.or(saved).unwrap_or(false),
        }
    }
    pub(crate) fn configure(&self, ctx: &Context) {
        for (theme, dark) in [(Theme::Dark, true), (Theme::Light, false)] {
            ctx.set_style_of(theme, style(dark));
        }
        ctx.set_theme(if self.dark { Theme::Dark } else { Theme::Light });
    }
    pub(crate) fn toggle(&mut self, ctx: &Context) -> std::io::Result<()> {
        self.dark = !self.dark;
        ctx.set_theme(if self.dark { Theme::Dark } else { Theme::Light });
        ctx.request_repaint();
        let Some(p) = &self.path else { return Ok(()) };
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = file
            .write_all(if self.dark { b"dark\n" } else { b"light\n" })
            .and_then(|_| file.sync_all());
        drop(file);
        let result = result.and_then(|_| fs::rename(&tmp, p));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layer_display_preserves_custom_colors_and_separates_themes() {
        let custom = Color32::from_rgb(23, 54, 12);
        assert_eq!(layer(custom, false), custom);
        for [r, g, b] in crate::COLORS {
            let c = Color32::from_rgb(r, g, b);
            assert_eq!(layer(c, true), c);
            assert_ne!(layer(c, false), c);
            assert_ne!(layer(c, false), light(crate::CANVAS));
        }
    }
    #[test]
    fn remembers_theme_and_allows_one_time_override() {
        let path = std::env::temp_dir().join(format!(
            "studio-theme-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ctx = Context::default();
        let mut a = Appearance::load(Some(&path), None);
        assert!(!a.dark);
        assert!(!Appearance::load(None, None).dark);
        a.configure(&ctx);
        a.toggle(&ctx).unwrap();
        assert!(Appearance::load(Some(&path), None).dark);
        assert!(!Appearance::load(Some(&path), Some(false)).dark);
        assert!(Appearance::load(Some(&path), None).dark);
        assert_ne!(resolve(crate::ACCENT, false), crate::ACCENT);
        a.toggle(&ctx).unwrap();
        assert!(!Appearance::load(Some(&path), None).dark);
        assert!(Appearance::load(Some(&path), Some(true)).dark);
        assert!(!Appearance::load(Some(&path), None).dark);
        fs::write(path.join("appearance.txt"), "invalid").unwrap();
        assert!(!Appearance::load(Some(&path), None).dark);
        fs::remove_file(path.join("appearance.txt")).unwrap();
        fs::remove_dir(path).unwrap();
    }
}

#[test]
fn readable_text_and_opaque_disabled_blend_in_both_themes() {
    fn lum(c: Color32) -> f32 {
        let [r, g, b, ..] = egui::Rgba::from(c).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    let contrast = |a, b| (lum(a).max(lum(b)) + 0.05) / (lum(a).min(lum(b)) + 0.05);
    for dark in [false, true] {
        let p = tones(dark);
        for fg in [p.text, p.muted, p.accent, p.good, p.warn, p.bad] {
            for bg in [p.bg, p.panel] {
                assert!(contrast(fg, bg) >= 4.5, "{fg:?} on {bg:?}");
            }
        }
        if !dark {
            assert_ne!(SHELL_INK, p.bad);
            assert_eq!(SHELL_PINK, Color32::from_rgb(236, 135, 191));
            assert_ne!(SHELL_PINK, p.bad);
            assert!(contrast(COUNT_TEXT, COUNT_BG) >= 4.5);
            for base in [p.bg, SHELL_SELECTION, SHELL_TOP, SHELL_BASE] {
                assert!(contrast(SHELL_INK, base) >= 3.);
            }
        }
        assert!(contrast(p.on_accent, p.accent) >= 4.5);
        assert!(contrast(p.accent, p.selected) >= 4.5);
        assert_eq!(
            style(dark).visuals.widgets.noninteractive.weak_bg_fill.a(),
            255
        );
    }
}

#[test]
fn studio_chrome_is_neutral_and_layer_colors_are_independent() {
    for dark in [false, true] {
        let p = tones(dark);
        for c in [
            p.bg,
            p.panel,
            p.raised,
            p.hover,
            p.selected,
            p.text,
            p.border,
            p.muted,
            p.accent,
            p.good,
            p.on_accent,
            resolve(crate::ACCENT, dark),
            resolve(crate::MUTED, dark),
        ] {
            assert_eq!(c.r(), c.g());
            assert_eq!(c.g(), c.b());
        }
        assert_ne!(p.bg, p.selected);
        assert_ne!(p.selected, p.hover);
        assert_ne!(p.bad, p.good);
        assert_eq!(resolve(crate::ACCENT, dark), p.accent);
        let custom = Color32::from_rgb(71, 217, 187);
        assert_eq!(layer(custom, dark), custom);
    }
}
