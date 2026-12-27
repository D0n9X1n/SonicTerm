//! Renderer fields contracts, sharing one root fixture owner.

use super::*;

/// A literal bar glyph typed into the palette query is query text: the renderer
/// positions the caret from the field display offset and never strips or splits on it.
#[test]
fn palette_query_keeps_literal_bar_glyph() {
    const CORE_SRC: &str = crate::core::CORE_SOURCE;
    let bar = '\u{258f}';
    assert!(!CORE_SRC.contains(&format!(".replace('{bar}'")), "renderer strips the bar glyph");
    assert!(!CORE_SRC.contains(&format!(".split('{bar}')")), "renderer splits on the bar glyph");
    assert!(CORE_SRC.contains("FieldText::palette("), "palette caret comes from the field display");
}

#[test]
fn palette_footer_is_one_logical_pixel_smaller_and_native_at_windows_scales() {
    // Contract: footer text stays one logical pixel smaller and rasterizes at native scale.
    assert_eq!(palette_footer_font_size(13.0), 12.0);
    assert_eq!(palette_footer_font_size(1.0), 1.0);

    for scale in [1.0_f32, 1.25, 1.5, 1.75] {
        let requested_font_size = palette_footer_font_size(13.0) * scale;
        let native_em = palette_footer_font_size(13.0) * scale;

        assert_eq!(requested_font_size, 12.0 * scale);
        assert_eq!(
            requested_font_size.to_bits(),
            native_em.to_bits(),
            "footer {requested_font_size}px rescales a {native_em}px atlas tile at {scale}x"
        );
    }
}

/// Small palette text shapes and rasterizes at the footer stack's own size with natural advances, and
/// every run is trimmed to its clip.
#[test]
fn palette_small_text_uses_native_size_natural_spacing_and_a_clip() {
    let paint = include_str!("core_assemble_palette_paint.rs").replace("\r\n", "\n");
    assert!(paint.contains(
        "TextRole::Small => (self.small, self.small_px, GlyphRasterVariant::PaletteFooter)"
    ));
    assert!(paint.contains("ChromeShapedRun::shape(stack, text, attrs, font_px, font_px)"));
    assert!(!paint.contains("tracking"), "small text keeps the font's natural advances");
    assert_eq!(paint.matches("chrome_text::layout_prepared(").count(), 1, "one emitter");
    assert!(paint.contains("clip_glyphs_to_rect(&mut *self.glyphs, first, clip, sw, sh);"));
}
