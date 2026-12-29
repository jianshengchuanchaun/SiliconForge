use eframe::egui::{self, Color32, Context, FontId};
use std::path::PathBuf;

const CJK_SAMPLE: &str = "设计工具";

pub(crate) fn install(ctx: &Context) {
    if let Some(data) = candidates().into_iter().find_map(load_rasterizable_cjk) {
        apply(ctx, data);
    }
}

fn candidates() -> Vec<PathBuf> {
    let windows = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut paths = vec![
        windows.join("Fonts/msyh.ttc"),
        windows.join("Fonts/simhei.ttf"),
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".into(),
    ];
    #[cfg(target_os = "macos")]
    paths.extend([
        "/System/Library/Fonts/Hiragino Sans GB.ttc".into(),
        "/System/Library/Fonts/PingFang.ttc".into(),
    ]);
    paths
}

fn load_rasterizable_cjk(path: PathBuf) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok()?;
    rasterizes_cjk(&data).then_some(data)
}

fn apply(ctx: &Context, data: Vec<u8>) {
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("cjk".into(), egui::FontData::from_owned(data).into());
    for family in fonts.families.values_mut() {
        family.push("cjk".into());
    }
    ctx.set_fonts(fonts);
}

fn rasterizes_cjk(data: &[u8]) -> bool {
    let ctx = Context::default();
    apply(&ctx, data.to_vec());
    let _ = ctx.run(Default::default(), |_| {});
    ctx.fonts(|fonts| {
        let galley =
            fonts.layout_no_wrap(CJK_SAMPLE.into(), FontId::proportional(18.), Color32::BLACK);
        let glyphs: Vec<_> = galley
            .rows
            .iter()
            .flat_map(|row| row.glyphs.iter())
            .collect();
        glyphs.len() == CJK_SAMPLE.chars().count()
            && glyphs
                .iter()
                .all(|glyph| glyph.uv_rect.size.x > 0.0 && glyph.uv_rect.size.y > 0.0)
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn inked_glyphs(ctx: &Context, sample: &str, font: FontId) -> usize {
        let galley = ctx.fonts(|f| f.layout_no_wrap(sample.into(), font, Color32::BLACK));
        galley
            .rows
            .iter()
            .flat_map(|row| row.glyphs.iter())
            .filter(|glyph| glyph.uv_rect.size.x > 0.0 && glyph.uv_rect.size.y > 0.0)
            .count()
    }

    #[test]
    fn studio_labels_rasterize_with_system_cjk_fallback() {
        let ctx = Context::default();
        install(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let sample = "设计工具逻辑综合布图规划布线时序分析";
        assert!(ctx.fonts(|f| f.has_glyphs(&FontId::proportional(14.), sample)));
        assert!(ctx.fonts(|f| f.has_glyphs(&FontId::monospace(12.), sample)));
        assert_eq!(
            inked_glyphs(&ctx, sample, FontId::proportional(18.)),
            sample.chars().count()
        );
        assert_eq!(
            inked_glyphs(&ctx, sample, FontId::monospace(12.)),
            sample.chars().count()
        );
    }

    #[test]
    fn mapped_but_empty_cjk_face_is_rejected() {
        let path = "/System/Library/PrivateFrameworks/FontServices.framework/Versions/A/Resources/Reserved/PingFangUI.ttc";
        let Ok(data) = std::fs::read(path) else {
            return;
        };
        assert!(
            !rasterizes_cjk(&data),
            "PingFangUI maps Chinese code points but does not rasterize them"
        );
    }
}
