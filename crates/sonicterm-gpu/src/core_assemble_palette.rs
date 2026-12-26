//! Assemble palette in the existing painter order, with no device work.

use super::*;
use paint::{PaletteFonts, PalettePainter, QueryStyle};
use sonicterm_render_model::boundary::ui::ui_tokens::PaletteColors;

#[path = "core_assemble_palette_paint.rs"]
mod paint;

impl GpuRenderer {
    /// Emit this phase into the borrowed frame scratch; the caller owns settlement and retries.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble_palette(
        &mut self,
        geometry: AssemblyGeometry<'_>,
        inputs: AssemblyUi<'_>,
        scratch: &mut frame_scratch::FrameScratch,
        palette: Option<&mut CommandPalette>,
        field_environment: u64,
        field_candidates: &mut PresentedFields,
        field_selection_bg: [f32; 4],
        field_selection_fg: [f32; 4],
    ) -> Option<PaletteLayout> {
        let AssemblyGeometry { surface_width_px: sw, surface_height_px: sh, .. } = geometry;
        let AssemblyUi { theme, ime, .. } = inputs;
        let palette = palette?;
        // The query text and caret come from the field display, so a literal bar glyph stays text.
        let field_text = FieldText::palette(palette, ime.map_or("", |ime| ime.preedit()));
        let layout =
            PaletteLayout::compute(palette, sw, sh, self.panel_padding, self.scale_factor)?;
        let style = QueryStyle {
            selection: (field_selection_bg, field_selection_fg),
            caret: (self.cursor_color, self.cursor_text_color),
            caret_fallback_w: (self.cell_w * 0.70).max(4.0),
            environment: field_environment,
            presented: self.presented_fields.palette.as_ref(),
        };
        let body_px = self.raster_px(self.font_size);
        let small_px = self.raster_px(palette_footer_font_size(self.font_size));
        // Colors follow the theme passed to this frame, as the rest of the chrome does.
        let mut painter = PalettePainter {
            layout: &layout,
            colors: PaletteColors::from_theme(theme),
            scrim: self.chrome_caches.palette.palette_for(theme).scrim,
            scale: self.scale_factor,
            surface: (sw, sh),
            atlas: &mut self.glyph_atlas,
            quads: &mut scratch.overlay_quads,
            glyphs: &mut scratch.overlay_glyphs,
        };
        painter.paint_boxes();
        if let (Some(body), Some(small)) =
            (self.font_stack.as_ref(), self.palette_footer_font_stack.as_ref())
        {
            // Without a shaper the panel still shows its shape; with one, text follows the boxes.
            let fonts = PaletteFonts { body, body_px, small, small_px };
            // Only an editable query's presented geometry serves pointer and IME.
            field_candidates.palette = painter.paint_query(fonts, field_text.as_ref(), style);
            painter.paint_lines(fonts, palette.mode());
        }
        Some(layout)
    }
}
