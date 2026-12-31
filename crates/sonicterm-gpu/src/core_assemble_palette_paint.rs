//! Paint one laid-out command palette into overlay quads and glyphs, with no device work.
//!
//! The painter measures text: it fits every label, note and shortcut into the rectangles of the
//! layout and cuts whatever crosses the list's or the field's edge, on the instances themselves, so
//! both presenters draw the same pixels.

use super::*;
use crate::field_geometry::FieldGeometry;
use sonicterm_render_model::boundary::cfg::theme::Color as ThemeRgb;
use sonicterm_render_model::boundary::ui::{
    command_label::shortcut_keys,
    command_palette::CommandPaletteMode,
    overlays::{
        split_line, PALETTE_BORDER, PALETTE_ESCAPE_LABEL, PALETTE_KEY_GAP, PALETTE_KEY_PAD_X,
        PALETTE_KEY_RADIUS, PALETTE_KEY_SIZE, PALETTE_PANEL_RADIUS, PALETTE_QUERY_MARK,
        PALETTE_QUERY_PAD_X, PALETTE_QUERY_RADIUS, PALETTE_ROW_BAR_INSET, PALETTE_ROW_BAR_W,
        PALETTE_ROW_COLUMN_GAP, PALETTE_ROW_LABEL_INDENT, PALETTE_ROW_PAD_X, PALETTE_ROW_RADIUS,
    },
    tabbar_view::Rect,
    tabs::fit_title_to_width,
    ui_tokens::PaletteColors,
};

/// Share of the font size that stands above the baseline when a line is centered in its box.
const BASELINE_RATIO: f32 = 0.8;

/// Width of the caret bar before an empty query's placeholder, in logical pixels. A block there would
/// hide part of the placeholder's first character.
const EMPTY_CARET_W: f32 = 2.0;

/// Gap between the query field's text and the mark or `Esc` beside it, in logical pixels.
const QUERY_SIDE_GAP: f32 = 10.0;

/// Fewest font sizes of width the query keeps; `Esc`, then the mark, give way before that.
const MIN_QUERY_EMS: f32 = 4.0;

/// Fewest font sizes of width worth drawing a cut note in, or a label beside a shortcut.
const MIN_PART_EMS: f32 = 3.0;

/// Font sizes of width the reason of a command that cannot run keeps before its label does. A row
/// too narrow for that and the start of the label is shared equally.
const MIN_REASON_EMS: f32 = 6.0;

/// Which of the renderer's two palette text sizes a run uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TextRole {
    /// The terminal font's size: the query, its mark and the row labels.
    Body,
    /// One logical pixel smaller: headings, notes, shortcuts, `Esc` and the footer.
    Small,
}

/// The two font stacks of the palette and their raster sizes.
#[derive(Clone, Copy)]
pub(super) struct PaletteFonts<'font> {
    pub(super) body: &'font sonicterm_engine::FontStack,
    pub(super) body_px: f32,
    pub(super) small: &'font sonicterm_engine::FontStack,
    pub(super) small_px: f32,
}

impl<'font> PaletteFonts<'font> {
    fn of(self, role: TextRole) -> (&'font sonicterm_engine::FontStack, f32, GlyphRasterVariant) {
        match role {
            TextRole::Body => (self.body, self.body_px, GlyphRasterVariant::Normal),
            TextRole::Small => (self.small, self.small_px, GlyphRasterVariant::PaletteFooter),
        }
    }
}

/// How the query field's marks are painted, and what the last presented field looked like.
#[derive(Clone, Copy)]
pub(super) struct QueryStyle<'frame> {
    /// Selected-text fill and ink.
    pub(super) selection: ([f32; 4], [f32; 4]),
    /// Caret fill and the ink of the character under it.
    pub(super) caret: ([f32; 4], [f32; 4]),
    /// Caret width where no character lies under it.
    pub(super) caret_fallback_w: f32,
    /// [`GpuRenderer::field_environment`] of this frame.
    pub(super) environment: u64,
    /// The field on screen now, whose horizontal scroll is kept while the caret fits.
    pub(super) presented: Option<&'frame FieldGeometry>,
}

/// The query field's text area and what stands beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct QuerySides {
    /// Where the query is drawn, scrolled and clipped.
    text: FieldRect,
    /// Left edge of the leading mark, when it fits.
    mark_x: Option<f32>,
    /// Left edge of `Esc`, when it fits.
    escape_x: Option<f32>,
}

/// Divide the field between the mark (`mark_w`, or `None` on a page that takes no text), the query
/// and `Esc`. A field too narrow for all three keeps `min_text_w` for the query first.
fn query_sides(
    field: Rect,
    mark_w: Option<f32>,
    escape_w: f32,
    min_text_w: f32,
    scale: f32,
) -> QuerySides {
    let pad = PALETTE_QUERY_PAD_X * scale;
    let gap = QUERY_SIDE_GAP * scale;
    let (left, right) = (field.x + pad, (field.x + field.w - pad).max(field.x + pad));
    let sides = |mark_w: Option<f32>, escape: bool| {
        let text_left = mark_w.map_or(left, |width| left + width + gap);
        let beside_text = escape_w + gap;
        let escape_room = if escape { beside_text } else { 0.0 };
        let text_right = right - escape_room;
        QuerySides {
            text: FieldRect {
                x: text_left,
                y: field.y,
                w: (text_right - text_left).max(0.0),
                h: field.h,
            },
            mark_x: mark_w.map(|_| left),
            escape_x: escape.then_some(right - escape_w),
        }
    };
    [sides(mark_w, true), sides(mark_w, false)]
        .into_iter()
        .find(|sides| sides.text.w >= min_text_w)
        .unwrap_or_else(|| sides(None, false))
}

/// Paints one palette layout into borrowed overlay lists.
pub(super) struct PalettePainter<'frame> {
    pub(super) layout: &'frame PaletteLayout,
    pub(super) colors: PaletteColors,
    /// Dim layer over the window under the panel.
    pub(super) scrim: [f32; 4],
    pub(super) scale: f32,
    pub(super) surface: (f32, f32),
    pub(super) atlas: &'frame mut GlyphAtlas,
    pub(super) quads: &'frame mut Vec<QuadInstance>,
    pub(super) glyphs: &'frame mut Vec<GlyphInstance>,
}

fn ink(color: ThemeRgb) -> ChromeColor {
    ChromeColor::rgb(color.red, color.green, color.blue)
}

fn field_rect(rect: Rect) -> FieldRect {
    FieldRect { x: rect.x, y: rect.y, w: rect.w, h: rect.h }
}

/// Baseline that centers a line of `font_px` in `rect`.
fn baseline_in(rect: Rect, font_px: f32) -> f32 {
    rect.y + (rect.h + font_px * BASELINE_RATIO) * 0.5
}

impl PalettePainter<'_> {
    fn px(&self, logical: f32) -> f32 {
        logical * self.scale
    }

    /// The color of a label, or of text that only informs.
    fn text_ink(&self, dim: bool) -> ChromeColor {
        ink(if dim { self.colors.dim } else { self.colors.label })
    }

    fn rounded(&mut self, rect: Rect, color: ThemeRgb, radius_px: f32) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            // When: rect is empty, as in a row cut to a sliver, a quad would still paint a line.
            return;
        }
        let (sw, sh) = self.surface;
        self.quads.push(QuadInstance::rounded(
            px_to_ndc(rect.x, rect.y, rect.w, rect.h, sw, sh),
            color.to_rgba_f32_linear(1.0),
            [rect.w, rect.h],
            radius_px,
        ));
    }

    /// A filled rounded box with a border of `border_px` inside `rect`.
    fn bordered(&mut self, rect: Rect, fill: ThemeRgb, border: ThemeRgb, radius_px: f32) {
        let border_px = self.px(PALETTE_BORDER).round().max(1.0);
        self.rounded(rect, border, radius_px);
        let inner = Rect {
            x: rect.x + border_px,
            y: rect.y + border_px,
            w: (rect.w - border_px * 2.0).max(0.0),
            h: (rect.h - border_px * 2.0).max(0.0),
        };
        self.rounded(inner, fill, (radius_px - border_px).max(0.0));
    }

    /// Paint the scrim, the panel, the query field's box, the selected row's fill and the footer's
    /// hairline. They need no font, so a palette without one still shows its shape.
    pub(super) fn paint_boxes(&mut self) {
        let layout = self.layout;
        let colors = self.colors;
        let (sw, sh) = self.surface;
        let scrim = layout.scrim;
        self.quads.push(QuadInstance::sharp(
            px_to_ndc(scrim.x, scrim.y, scrim.w, scrim.h, sw, sh),
            self.scrim,
        ));
        self.bordered(layout.border, colors.panel, colors.border, self.px(PALETTE_PANEL_RADIUS));
        // The accent marks a field that takes text; a page's title sits in a quiet box.
        let edge = if layout.query_editable { colors.accent } else { colors.border };
        self.bordered(layout.query_row, colors.field, edge, self.px(PALETTE_QUERY_RADIUS));
        if let Some(row) = layout.selected_row.and_then(|index| layout.rows.get(index)) {
            // Only the part inside the list is filled, so a cut row keeps rounded corners.
            self.rounded(row.rect, colors.selected, self.px(PALETTE_ROW_RADIUS));
            let inset = self.px(PALETTE_ROW_BAR_INSET);
            let bar = Rect {
                y: row.rect.y + inset,
                w: self.px(PALETTE_ROW_BAR_W).round().max(1.0),
                h: (row.rect.h - inset * 2.0).max(0.0),
                ..row.rect
            };
            self.rounded(bar, colors.accent, bar.w * 0.5);
        }
        if let Some(footer) = &layout.footer {
            let hairline_px = self.px(PALETTE_BORDER).round().max(1.0);
            let rect = footer.rect;
            self.quads.push(QuadInstance::sharp(
                px_to_ndc(rect.x, rect.y, rect.w, hairline_px, sw, sh),
                colors.border.to_rgba_f32_linear(1.0),
            ));
        }
    }

    /// Paint every line below the query field: headings, rows, the empty state and the footer.
    pub(super) fn paint_lines(&mut self, fonts: PaletteFonts<'_>, mode: CommandPaletteMode) {
        let layout = self.layout;
        let pad = self.px(PALETTE_ROW_PAD_X);
        let dim = ink(self.colors.dim);
        let bold = ChromeAttrs { bold: true, italic: false };
        let list = field_rect(layout.list);
        for heading in &layout.headings {
            let left = heading.line.x + pad;
            let width = (heading.line.w - pad * 2.0).max(0.0);
            let baseline = baseline_in(heading.line, fonts.small_px);
            self.fitted(
                fonts,
                TextRole::Small,
                bold,
                &heading.label,
                dim,
                (left, baseline),
                width,
                list,
            );
        }
        for index in 0..layout.rows.len() {
            self.paint_row(fonts, index, mode);
        }
        if let Some(label) = &layout.empty_label {
            let row_h =
                self.px(sonicterm_render_model::boundary::ui::command_palette::ROW_HEIGHT as f32);
            let line = Rect { h: row_h, ..layout.list };
            let width = (line.w - pad * 2.0).max(0.0);
            let regular = ChromeAttrs::default();
            let label_ink = ink(self.colors.label);
            let at = (line.x + pad, baseline_in(line, fonts.body_px));
            self.fitted(fonts, TextRole::Body, regular, label, label_ink, at, width, list);
            if let Some(hint) = &layout.empty_hint {
                let below = Rect { y: line.y + row_h, h: (layout.list.h - row_h).max(0.0), ..line };
                let at = (line.x + pad, baseline_in(below, fonts.small_px));
                self.fitted(fonts, TextRole::Small, regular, hint, dim, at, width, list);
            }
        }
        if let Some(footer) = &layout.footer {
            // The footer lines up with the row labels above it.
            let indent = self.px(PALETTE_ROW_LABEL_INDENT);
            let left = layout.list.x + pad + indent;
            let width = (layout.list.w - pad * 2.0 - indent).max(0.0);
            let at = (left, baseline_in(footer.rect, fonts.small_px));
            let clip = field_rect(footer.rect);
            let regular = ChromeAttrs::default();
            // A refusal reads as strongly as a label; key help stays quiet.
            let text = &footer.label;
            let color = self.text_ink(!footer.is_error);
            self.fitted(fonts, TextRole::Small, regular, text, color, at, width, clip);
        }
    }

    /// Paint one row: swatch and label from the left, shortcut and then note from the right. The
    /// note gives way first, then the label is cut before the shortcut. The reason of a command that
    /// cannot run keeps its first words even where that cuts the label.
    fn paint_row(&mut self, fonts: PaletteFonts<'_>, index: usize, mode: CommandPaletteMode) {
        let layout = self.layout;
        let row = layout.rows[index];
        let clip = field_rect(row.rect);
        let dim = ink(self.colors.dim);
        let disabled = layout.row_disabled[index];
        // The selected row's label takes the accent; one that cannot run stays dim.
        let label_ink = if layout.selected_row == Some(index) && !disabled {
            ink(self.colors.selected_label)
        } else {
            // When: the row is not `selected_row` or is `disabled`, it keeps the list's own colors.
            self.text_ink(disabled)
        };
        let pad = self.px(PALETTE_ROW_PAD_X);
        let gap = self.px(PALETTE_ROW_COLUMN_GAP);
        let regular = ChromeAttrs::default();
        let baseline = baseline_in(row.line, fonts.body_px);
        let mut left = row.line.x + pad + self.px(PALETTE_ROW_LABEL_INDENT);
        let mut right = (row.line.x + row.line.w - pad).max(left);
        if let Some(hex) = &layout.row_swatches[index] {
            left += self.paint_swatch(hex, row.line, clip, left);
        }
        let label = layout.row_labels[index].as_str();
        if disabled && matches!(mode, CommandPaletteMode::Confirm | CommandPaletteMode::Agents) {
            // When: disabled text explains a page, it must stay whole, on two smaller lines if needed.
            self.explanation(
                fonts,
                label,
                dim,
                Rect { x: left, w: right - left, ..row.line },
                clip,
            );
            return;
        }
        let label_w = self.palette_text_width(fonts, TextRole::Body, regular, label);
        if let Some(shortcut) = &layout.row_shortcuts[index] {
            let keys = self.key_widths(fonts, shortcut);
            let gaps = self.px(PALETTE_KEY_GAP).round() * keys.len().saturating_sub(1) as f32;
            let shortcut_w = keys.iter().map(|(_, width)| width).sum::<f32>() + gaps;
            let label_right = right - shortcut_w - gap;
            if label_right - left >= label_w.min(fonts.body_px * MIN_PART_EMS) {
                // The shortcut fits beside at least the start of the label.
                let selected = layout.selected_row == Some(index);
                self.paint_keys(fonts, &keys, selected, (right - shortcut_w, row.line), clip);
                right = label_right;
            }
        }
        if let Some(note) = &layout.row_notes[index] {
            let beside_label = right - left - label_w - gap;
            // A reason may take room from the label, which keeps its own start.
            let both = (right - left - gap).max(0.0);
            let kept = (both - fonts.body_px * MIN_PART_EMS)
                .max(both * 0.5)
                .min(fonts.small_px * MIN_REASON_EMS);
            let room = beside_label.max(if disabled { kept } else { beside_label });
            let note_w = self.palette_text_width(fonts, TextRole::Small, regular, note);
            if disabled || note_w <= room || room >= fonts.small_px * MIN_PART_EMS {
                // The note is right-aligned, whole or cut; only a reason is drawn however short.
                let shown_w = note_w.min(room);
                let at = (right - shown_w, baseline);
                self.fitted(fonts, TextRole::Small, regular, note, dim, at, shown_w, clip);
                if shown_w > beside_label {
                    right -= shown_w + gap;
                }
            }
        }
        let at = (left, baseline);
        self.fitted(fonts, TextRole::Body, regular, label, label_ink, at, right - left, clip);
    }

    /// The keys of `shortcut` with the widths of their caps.
    fn key_widths<'text>(
        &self,
        fonts: PaletteFonts<'_>,
        shortcut: &'text str,
    ) -> Vec<(&'text str, f32)> {
        let least = self.px(PALETTE_KEY_SIZE).round();
        let pads = self.px(PALETTE_KEY_PAD_X).round() * 2.0;
        shortcut_keys(shortcut)
            .into_iter()
            .map(|key| {
                let name_w =
                    self.palette_text_width(fonts, TextRole::Small, ChromeAttrs::default(), key);
                (key, (name_w + pads).max(least))
            })
            .collect()
    }

    /// Paint a shortcut's key caps from `left` on, centered in `line` and cut to `clip`.
    fn paint_keys(
        &mut self,
        fonts: PaletteFonts<'_>,
        keys: &[(&str, f32)],
        selected: bool,
        (mut left, line): (f32, Rect),
        clip: FieldRect,
    ) {
        let colors = self.colors;
        let (edge, name) = if selected {
            (colors.accent, ink(colors.selected_label))
        } else {
            // When: not `selected`, the caps stay quiet and only their names read as labels.
            (colors.border, ink(colors.label))
        };
        let size = self.px(PALETTE_KEY_SIZE).round();
        let top = (line.y + (line.h - size) * 0.5).round();
        // The list's edge cuts a cap as it cuts the row's text.
        let shown_top = top.max(clip.y);
        let shown_h = (top + size).min(clip.bottom()) - shown_top;
        let gap = self.px(PALETTE_KEY_GAP).round();
        let regular = ChromeAttrs::default();
        let baseline = baseline_in(line, fonts.small_px);
        for (key, width) in keys {
            let cap = Rect { x: left, y: shown_top, w: *width, h: shown_h };
            self.bordered(cap, colors.key, edge, self.px(PALETTE_KEY_RADIUS));
            let name_w = self.palette_text_width(fonts, TextRole::Small, regular, key);
            let at = (left + (width - name_w) * 0.5, baseline);
            self.fitted(fonts, TextRole::Small, regular, key, name, at, name_w, clip);
            left += width + gap;
        }
    }

    /// Paint a color row's swatch at `left` and return how far it moves the label.
    fn paint_swatch(&mut self, hex: &str, line: Rect, clip: FieldRect, left: f32) -> f32 {
        let (sw, sh) = self.surface;
        let size = self.px(14.0).round();
        let top = (line.y + (line.h - size) * 0.5).round();
        // The list's edge cuts a swatch as it cuts the row's text.
        let shown_top = top.max(clip.y);
        let height = (top + size).min(clip.bottom()) - shown_top;
        if height > 0.0 {
            self.quads.push(QuadInstance::rounded(
                px_to_ndc(left, shown_top, size, height, sw, sh),
                hex_to_premultiplied_rgba(hex, 1.0),
                [size, height],
                self.px(4.0),
            ));
        }
        size + self.px(PALETTE_ROW_PAD_X)
    }

    /// Paint text that must not be cut while it can be helped: one line at the body size, else two
    /// at the small size, the second cut only when even that is too little.
    fn explanation(
        &mut self,
        fonts: PaletteFonts<'_>,
        text: &str,
        color: ChromeColor,
        line: Rect,
        clip: FieldRect,
    ) {
        let regular = ChromeAttrs::default();
        if self.palette_text_width(fonts, TextRole::Body, regular, text) <= line.w {
            // When: the text fits line.w at the body size, it is an ordinary row.
            let at = (line.x, baseline_in(line, fonts.body_px));
            self.fitted(fonts, TextRole::Body, regular, text, color, at, line.w, clip);
            return;
        }
        let advances = self.palette_text_advances(fonts, TextRole::Small, regular, text);
        let (first, second) = split_line(text, &advances, line.w);
        // Text that already fits at the small size stays one centered line.
        let count = if second.is_empty() { 1 } else { 2 };
        let line_h = (fonts.small_px * 1.2).min(line.h * 0.5);
        let top = line.y + (line.h - line_h * count as f32) * 0.5;
        for (position, part) in [first, second].into_iter().take(count).enumerate() {
            let slot = Rect { y: top + line_h * position as f32, h: line_h, ..line };
            let at = (line.x, baseline_in(slot, fonts.small_px));
            self.fitted(fonts, TextRole::Small, regular, part, color, at, line.w, clip);
        }
    }

    /// Paint the query field's text between its mark and `Esc`, with selection and caret, and return
    /// the geometry an editable field presents. `text` is `None` on a page whose field is a title.
    pub(super) fn paint_query(
        &mut self,
        fonts: PaletteFonts<'_>,
        text: Option<&FieldText>,
        style: QueryStyle<'_>,
    ) -> Option<FieldGeometry> {
        let layout = self.layout;
        let field = layout.query_row;
        let dim = ink(self.colors.dim);
        let regular = ChromeAttrs::default();
        let whole = field_rect(field);
        let mark_w = text
            .map(|_| self.palette_text_width(fonts, TextRole::Body, regular, PALETTE_QUERY_MARK));
        let escape_w =
            self.palette_text_width(fonts, TextRole::Small, regular, PALETTE_ESCAPE_LABEL);
        let min_text_w = fonts.body_px * MIN_QUERY_EMS;
        let sides = query_sides(field, mark_w, escape_w, min_text_w, self.scale);
        let baseline = baseline_in(field, fonts.body_px);
        if let (Some(mark_x), Some(mark_w)) = (sides.mark_x, mark_w) {
            self.fitted(
                fonts,
                TextRole::Body,
                regular,
                PALETTE_QUERY_MARK,
                dim,
                (mark_x, baseline),
                mark_w,
                whole,
            );
        }
        if let Some(escape_x) = sides.escape_x {
            self.fitted(
                fonts,
                TextRole::Small,
                regular,
                PALETTE_ESCAPE_LABEL,
                dim,
                (escape_x, baseline),
                escape_w,
                whole,
            );
        }
        let Some(text) = text else {
            // When: text is None, the field names the page; it has no caret and keeps every word it can.
            let line = Rect { x: sides.text.x, w: sides.text.w, ..field };
            self.explanation(fonts, &layout.query_label, ink(self.colors.label), line, whole);
            return None;
        };
        // An empty query paints its placeholder, which is not selectable.
        let empty = text.label.is_empty();
        let placeholder = layout.query_placeholder.as_deref().unwrap_or_default();
        let (painted, caret, selection, color) = if empty {
            (placeholder, 0, None, dim)
        } else {
            // When: the query is not empty, its own text, caret and selection are painted.
            (text.label.as_str(), text.caret, text.selection.clone(), ink(self.colors.label))
        };
        let caret_h = (fonts.body_px * 1.3).min(field.h - self.px(8.0));
        let placement = FieldPlacement {
            kind: FieldKind::Palette,
            clip: sides.text,
            hit_area: whole,
            caret_y: field.y + (field.h - caret_h) * 0.5,
            caret_h,
            caret_fallback_w: if empty {
                self.px(EMPTY_CARET_W)
            } else {
                // When: the query is not empty, the caret after its last character is a block.
                style.caret_fallback_w
            },
            font_size_px: fonts.body_px,
            native_em_px: fonts.body_px,
        };
        // One shaped run feeds caret, highlight, scroll, and the painted glyphs.
        let Some(run) = chrome_text::ChromeShapedRun::shape(
            fonts.body,
            painted,
            regular,
            fonts.body_px,
            fonts.body_px,
        ) else {
            // When: the query does not shape, nothing is painted, so every visible character is missing.
            chrome_text::note_unshaped_chrome(painted);
            return None;
        };
        let geometry = plan_field(
            placement,
            &FieldBoundaries::from_run(&run),
            text,
            caret,
            selection,
            style.environment,
            style.presented,
        );
        // The placeholder starts beside the caret bar instead of under it.
        let caret_room = self.px(EMPTY_CARET_W + 2.0);
        let text_x = geometry.text_x + if empty { caret_room } else { 0.0 };
        let first_glyph = self.glyphs.len();
        // Tofu outlines are drawn after the selection and caret quads.
        let tofu =
            self.run_glyphs(fonts, TextRole::Body, &run, color, (text_x, baseline), sides.text);
        let mut marks = Vec::new();
        if let Some(highlight) = geometry.selection {
            marks.push(crate::cursor::FieldMark {
                rect: (highlight.x, highlight.y, highlight.w, highlight.h),
                background: style.selection.0,
                foreground: style.selection.1,
            });
        }
        let caret = geometry.caret;
        if caret.w > 0.0 && caret.h > 0.0 {
            // A field too small to show any caret clips it to zero area, and no block is drawn.
            marks.push(crate::cursor::FieldMark {
                rect: (caret.x, caret.y, caret.w, caret.h),
                background: style.caret.0,
                foreground: style.caret.1,
            });
        }
        let (sw, sh) = self.surface;
        let overlay_glyph_instances = &mut *self.glyphs;
        crate::cursor::paint_field_marks(
            &mut *self.quads,
            &mut overlay_glyph_instances[first_glyph..],
            tofu,
            &marks,
            sw,
            sh,
        );
        Some(geometry)
    }

    /// The shaped `(cluster byte, advance)` pairs of `text`; empty when it does not shape.
    fn palette_text_advances(
        &self,
        fonts: PaletteFonts<'_>,
        role: TextRole,
        attrs: ChromeAttrs,
        text: &str,
    ) -> Vec<(usize, f32)> {
        let (stack, font_px, _) = fonts.of(role);
        chrome_text::shaped_advances(stack, text, attrs, font_px, font_px).unwrap_or_default()
    }

    /// Shaped width of `text`, rounded up so text drawn at that width is never cut.
    fn palette_text_width(
        &self,
        fonts: PaletteFonts<'_>,
        role: TextRole,
        attrs: ChromeAttrs,
        text: &str,
    ) -> f32 {
        self.palette_text_advances(fonts, role, attrs, text)
            .iter()
            .map(|(_, advance)| advance)
            .sum::<f32>()
            .ceil()
    }

    /// Paint one line from `at` (left edge, baseline), cut with an ellipsis to `width` and clipped to
    /// `clip`.
    #[allow(clippy::too_many_arguments)]
    fn fitted(
        &mut self,
        fonts: PaletteFonts<'_>,
        role: TextRole,
        attrs: ChromeAttrs,
        text: &str,
        color: ChromeColor,
        at: (f32, f32),
        width: f32,
        clip: FieldRect,
    ) {
        if text.is_empty() || width <= 0.0 {
            // When: text is empty or width leaves no room, there is nothing to draw.
            return;
        }
        let (stack, font_px, _) = fonts.of(role);
        let shape =
            |text| chrome_text::ChromeShapedRun::shape(stack, text, attrs, font_px, font_px);
        let Some(run) = shape(text) else {
            // When: the line does not shape, its characters are reported instead of guessed.
            chrome_text::note_unshaped_chrome(text);
            return;
        };
        let advances: Vec<(usize, f32)> = run.advances().collect();
        let whole_w: f32 = advances.iter().map(|(_, advance)| advance).sum();
        let tofu = if whole_w <= width {
            self.run_glyphs(fonts, role, &run, color, at, clip)
        } else {
            // When: whole_w passes width, the line is cut at a grapheme and shaped again with `…`.
            let ellipsis_w =
                self.palette_text_advances(fonts, role, attrs, "…").iter().map(|(_, w)| w).sum();
            let cut = fit_title_to_width(text, &advances, ellipsis_w, width).text;
            match shape(&cut) {
                Some(run) => self.run_glyphs(fonts, role, &run, color, at, clip),
                None => Vec::new(),
            }
        };
        self.quads.extend(tofu);
    }

    /// Emit a shaped run's glyphs, trimmed at `clip`, and return its missing-glyph outlines.
    fn run_glyphs(
        &mut self,
        fonts: PaletteFonts<'_>,
        role: TextRole,
        run: &chrome_text::ChromeShapedRun<'_>,
        color: ChromeColor,
        at: (f32, f32),
        clip: FieldRect,
    ) -> Vec<QuadInstance> {
        let (stack, _, variant) = fonts.of(role);
        let (sw, sh) = self.surface;
        let mut rasterizer = stack.clone();
        let laid_out = chrome_text::layout_prepared(
            run,
            &mut rasterizer,
            &mut *self.atlas,
            color,
            at,
            self.surface,
            Some(ChromeClip { x: clip.x, y: clip.y, w: clip.w, h: clip.h }),
            variant,
        );
        let first = self.glyphs.len();
        self.glyphs.extend(laid_out.glyphs);
        // Layout only culls whole glyphs; one crossing the edge is trimmed here.
        clip_glyphs_to_rect(&mut *self.glyphs, first, clip, sw, sh);
        laid_out.missing_boxes
    }
}

#[cfg(test)]
#[path = "core_assemble_palette_paint_tests.rs"]
mod core_assemble_palette_paint_tests;
