//! Studio colors are presentation only. The layer palette is owned by each document.
use eframe::egui::{self, Color32, Context, Theme, Ui};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) fn color(ui: &Ui, dark: Color32) -> Color32 {
    if ui.visuals().dark_mode {
        dark
    } else {
        light(dark)
    }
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

fn light(dark: Color32) -> Color32 {
    let (r, g, b) = match dark.to_array() {
        [11, 16, 24, _] => (249, 251, 253),
        [24, 30, 41, _] => (243, 247, 252),
        [51, 66, 86, _] => (192, 204, 215),
        [50, 79, 93, _] => (147, 170, 190),
        [71, 217, 187, _] => (0, 110, 100),
        [147, 164, 184, _] => (77, 98, 122),
        [231, 240, 249, _] => (18, 40, 64),
        [13, 20, 30, _] => (239, 244, 249),
        [24, 35, 49, _] | [21, 30, 43, _] | [20, 32, 46, _] => (255, 255, 255),
        [47, 63, 81, _] | [51, 66, 85, _] | [44, 63, 82, _] => (201, 214, 226),
        [32, 48, 66, _] => (228, 240, 250),
        [23, 64, 68, _] | [22, 62, 66, _] | [21, 53, 61, _] => (213, 243, 237),
        [123, 187, 255, _] | [113, 182, 252, _] => (22, 92, 173),
        [188, 164, 252, _] => (115, 69, 175),
        [255, 146, 132, _] | [255, 128, 128, _] => (180, 46, 51),
        [247, 194, 111, _] | [243, 191, 102, _] | [249, 193, 112, _] => (139, 79, 9),
        _ if dark == Color32::LIGHT_RED => (180, 46, 51),
        _ if dark == Color32::LIGHT_YELLOW => (139, 79, 9),
        _ if dark == Color32::LIGHT_GREEN => (0, 110, 100),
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
        if self.dark { c } else { light(c) }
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
            dark: mode.or(saved).unwrap_or(true),
        }
    }
    pub(crate) fn configure(&self, ctx: &Context) {
        let mut style = (*ctx.style_of(Theme::Dark)).clone();
        style.visuals = egui::Visuals::light();
        style.visuals.panel_fill = Color32::from_rgb(245, 248, 252);
        style.visuals.window_fill = Color32::WHITE;
        style.visuals.extreme_bg_color = Color32::from_rgb(236, 242, 248);
        style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(31, 53, 76);
        style.visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(33, 54, 77);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(225, 234, 243);
        style.visuals.selection.bg_fill = Color32::from_rgb(198, 237, 231);
        style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, light(crate::ACCENT));
        ctx.set_style_of(Theme::Light, style);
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
        assert!(a.dark);
        a.configure(&ctx);
        a.toggle(&ctx).unwrap();
        assert!(!Appearance::load(Some(&path), None).dark);
        assert!(Appearance::load(Some(&path), Some(true)).dark);
        assert_ne!(light(crate::ACCENT), crate::ACCENT);
        a.toggle(&ctx).unwrap();
        assert!(Appearance::load(Some(&path), None).dark);
        fs::remove_file(path.join("appearance.txt")).unwrap();
        fs::remove_dir(path).unwrap();
    }
}
