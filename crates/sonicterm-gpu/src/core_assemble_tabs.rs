//! Assemble tabs in the existing painter order, with no device work.

use super::*;
use crate::chrome_cache::{ChromeRunKey, ChromeStack};
use crate::chrome_text::ChromeTextLayout;
use crate::color::chrome_color_to_linear_rgba;
use sonicterm_render_model::boundary::ui::tabbar_view::{CLOSE_GLYPH, CLOSE_ICON_SIZE};
use sonicterm_types::GlyphRasterVariant;

/// Opacity of the soft fill behind the close icon while the pointer is on it.
const CLOSE_HOVER_FILL_ALPHA: f32 = 0.14;

/// Space between the end of a fading title and the close icon, in logical pixels.
const CLOSE_TITLE_GAP: f32 = 2.0;

/// Length of a title's fade before the close icon as a share of the title's raster size: about two
/// cells.
const CLOSE_TITLE_FADE_EM: f32 = 1.2;

impl GpuRenderer {
    /// Emit this phase into the borrowed frame scratch; the caller owns settlement and retries.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble_tabs(
        &mut self,
        geometry: AssemblyGeometry<'_>,
        inputs: AssemblyUi<'_>,
        scratch: &mut frame_scratch::FrameScratch,
    ) -> crate::cursor::RecolorBounds {
        let AssemblyGeometry { surface_width_px: sw, surface_height_px: sh, .. } = geometry;
        let AssemblyUi {
            theme, tabs, process_privileged, hover_tab_idx, close_icon, tab_now, ..
        } = inputs;
        let frame_scratch::FrameScratch { glyphs: glyph_instances, quads, .. } = scratch;
        // Title glyphs can reach above the padded band, so their ink is measured from here.
        let tab_glyph_start = glyph_instances.len();
        if self.tab_bar_visible {
            // When: `self.tab_bar_visible` — a hidden bar reserves no height,
            // so its strip, tab quads, and titles are all skipped.
            let insertion_slot = self.drag_chip.as_ref().and_then(|c| c.insertion_slot);
            let source_tab_idx = self.drag_chip.as_ref().and_then(|c| c.source_tab_idx);
            let source_alpha = self.drag_chip.as_ref().map(|c| c.source_alpha).unwrap_or(1.0);
            let layout = TabBarLayout::compute_with_insertion_slot(
                tabs,
                sw,
                self.tab_bar_logical_height(),
                insertion_slot,
            )
            .with_top_offset(self.tab_bar_y_offset());
            // Round 3 — premium browser-style chrome.
            // The structural colors come from `ui_tokens`, decoupled from
            // the terminal palette so every theme renders the same modern
            // tab bar. The theme.tab.* colors remain authoritative for
            // the title text (active vs inactive fg) so per-theme accents
            // still read through.
            let ui_palette = self.chrome_caches.palette.palette_for(theme);
            // `tok::BG_BASE` is a hardcoded near-black
            // (`#0B0E14`) that is indistinguishable from most dark
            // themes' `theme.background` — the tab bar drew correctly
            // (diagnostic confirmed 6 quads pinned at NDC
            // bottom with alpha 1.0) but the bar bg was the *same
            // pixel value* as the cell-grid bg, so it disappeared.
            // Switch to `ui_palette.bg_base` which is theme-derived
            // (`theme.background` shifted -8% lightness) so every
            // theme gets visible contrast automatically.
            let bar_bg = ui_palette.bg_base;
            // Theme-driven accent (was hardcoded ACCENT_BLUE — broke gruvbox/etc.).
            let accent_blue = ui_palette.accent;
            let separator = ui_palette.border_subtle;
            emit_tab_bar_quads(
                &mut *quads,
                &layout,
                &TabBarQuadParams {
                    accent: accent_blue,
                    separator,
                    border: bar_bg,
                    hover_tab_idx,
                    surface: (sw, sh),
                    active_panel_marker_alpha: if self.window_focused {
                        ACTIVE_PANEL_MARKER_ALPHA_FOCUSED
                    } else {
                        ACTIVE_PANEL_MARKER_ALPHA_UNFOCUSED
                    },
                },
            );
            for t in &layout.tabs {
                // If this tab is the source of
                // a live drag, overlay a translucent bar-bg quad to
                // dim it to roughly `source_alpha` perceived opacity.
                // The quad is painted AFTER the tab body so it dims
                // everything in the tab's footprint.
                if source_tab_idx == Some(t.idx) {
                    let dim = ((1.0 - source_alpha.clamp(0.0, 1.0)) * 0.45).clamp(0.0, 1.0);
                    let overlay = with_premultiplied_alpha(bar_bg, dim);
                    quads.push(QuadInstance {
                        rect: px_to_ndc(t.bg_rect.x, t.bg_rect.y, t.bg_rect.w, t.bg_rect.h, sw, sh),
                        color: overlay,
                        ..Default::default()
                    });
                }
            }

            // Tab titles are laid out per-tab so each run can be centered
            // by its measured glyph width instead of approximating with
            // column-padding spaces across one long synthetic string.
            let bar_h = self.tab_bar_logical_height();
            let bar_y = self.tab_bar_y_offset();
            let tab_raster_px = self.tab_title_font.raster_px();
            // Center the title using tab_raster_px in the same raster-pixel space as bar_h and bar_y.
            let title_top = bar_y + ((bar_h - tab_raster_px * 1.2) / 2.0).max(0.0);
            let tab_baseline_y = title_top + tab_raster_px * 0.95;
            let mut tab_rasterizer = self.tab_title_font.stack().cloned();
            // The close cross is smaller than the title. The small chrome view of the same fonts
            // rasterizes it at that size, because a title tile sampled down gets ragged strokes.
            let close_px = self.raster_px(palette_footer_font_size(self.font_size));
            let mut close_rasterizer =
                close_icon.and(self.palette_footer_font_stack.as_ref()).cloned();
            // Kept titles are keyed by tab position; a closed tab's slot is dropped.
            let title_font_key = self.tab_title_font.key();
            let title_fallback_epoch = self.tab_title_font.fallback_epoch();
            self.chrome_caches.titles.retain_tabs(layout.tabs.len());
            for (position, t) in layout.tabs.iter().enumerate() {
                let Some(tab) = tabs.tabs().get(t.idx) else {
                    // When: `tabs.tabs().get(t.idx)` is None — the layout
                    // outlived a closed tab, so there is no title to draw.
                    continue;
                };
                let active = layout.active == Some(t.idx);
                let active_panel_focused = active && self.window_focused;
                let hovered = hover_tab_idx == t.idx as u32;
                let icon = close_icon.filter(|_| hovered && t.close_x_rect.w > 0.0);
                // The content the tab was measured with, so the drawn text matches its width.
                let content = TabContent::of(tab, tab_now, active, process_privileged);
                let markers = TabMarkers { privileged: content.privileged };
                let text_px =
                    t.title_rect.w - privilege_marker_reserve_px(markers, self.scale_factor);
                let badge_alpha = if source_tab_idx == Some(t.idx) { source_alpha } else { 1.0 };
                if let (Some(stack), Some(rasterizer)) =
                    (self.tab_title_font.stack(), tab_rasterizer.as_mut())
                {
                    let mut color = tab_title_color(
                        tab.custom_color.as_deref(),
                        active,
                        hovered,
                        active_panel_focused,
                        self.tab_active_fg,
                        self.tab_inactive_fg,
                    );
                    if source_tab_idx == Some(t.idx) {
                        color = scale_chrome_text_alpha(color, source_alpha);
                    }
                    let display = content.display_text();
                    let probe = crate::chrome_cache::TitleProbe {
                        text: &display,
                        font_key: title_font_key,
                        fallback_epoch: title_fallback_epoch,
                        raster_px: tab_raster_px,
                        text_px,
                    };
                    // A warm, unchanged title draws from its kept run with no shaping.
                    let draw = self.chrome_caches.titles.prepare(
                        position,
                        &probe,
                        stack,
                        self.chrome_reuse,
                    );
                    let title = self.chrome_caches.titles.drawn(&draw);
                    let placement = tab_title_block_placement(
                        t.title_rect,
                        title.width_px,
                        markers,
                        self.scale_factor,
                    );
                    emit_tab_markers(&mut *quads, &placement, &ui_palette, badge_alpha, (sw, sh));
                    let title_clip = Some(ChromeClip {
                        x: placement.text_clip.x,
                        y: placement.text_clip.y,
                        w: placement.text_clip.w,
                        h: placement.text_clip.h,
                    });
                    let title_origin = (placement.text_x, tab_baseline_y);
                    let mut final_layout = crate::chrome_cache::layout_title(
                        stack,
                        rasterizer,
                        &mut self.glyph_atlas,
                        &title,
                        crate::chrome_cache::TitlePlacement {
                            marker: content.status_slot().map(|(offset, marker)| {
                                (
                                    offset,
                                    marker,
                                    scale_chrome_text_alpha(
                                        status_color(marker, theme),
                                        badge_alpha,
                                    ),
                                )
                            }),
                            color,
                            raster_px: tab_raster_px,
                            origin: title_origin,
                            screen: (sw, sh),
                            clip: title_clip,
                        },
                    );
                    if icon.is_some() {
                        // The drawn letters fade; the kept title and its cut stay as they are.
                        let scale = t.close_x_rect.w / CLOSE_ICON_SIZE;
                        fade_title_before(
                            &mut final_layout,
                            t.close_x_rect.x - CLOSE_TITLE_GAP * scale,
                            tab_raster_px * CLOSE_TITLE_FADE_EM,
                            sw,
                        );
                    }
                    glyph_instances.extend(final_layout.glyphs);
                    quads.extend(final_layout.missing_boxes);
                    if let (Some(icon), Some(stack), Some(rasterizer)) =
                        (icon, self.palette_footer_font_stack.as_ref(), close_rasterizer.as_mut())
                    {
                        let mut utf8 = [0; 4];
                        let text = CLOSE_GLYPH.encode_utf8(&mut utf8);
                        let key = ChromeRunKey::new(
                            ChromeStack::PaletteFooter,
                            ChromeAttrs::default(),
                            close_px,
                            close_px,
                        );
                        let runs = &mut self.chrome_caches.runs;
                        let handle = runs.prepare(stack, text, key, self.chrome_reuse);
                        // A font that cannot shape the cross leaves the square, which still closes.
                        let glyph = runs.view(&handle).map_or_else(Default::default, |run| {
                            crate::chrome_text::layout_view(
                                run,
                                rasterizer,
                                &mut self.glyph_atlas,
                                self.tab_active_fg,
                                (t.close_x_rect.x, tab_baseline_y),
                                (sw, sh),
                                None,
                                GlyphRasterVariant::PaletteFooter,
                            )
                        });
                        emit_close_icon(
                            (&mut *quads, &mut *glyph_instances),
                            glyph,
                            t.close_x_rect,
                            close_icon_colors(
                                icon,
                                self.tab_inactive_fg,
                                self.tab_active_fg,
                                bar_bg,
                            ),
                            (sw, sh),
                        );
                    }
                } else if markers != TabMarkers::default() {
                    // When: the tab has `markers` but no title font stack, the vector markers paint alone.
                    let placement =
                        tab_title_block_placement(t.title_rect, 0.0, markers, self.scale_factor);
                    emit_tab_markers(&mut *quads, &placement, &ui_palette, badge_alpha, (sw, sh));
                }
            }
        }
        crate::cursor::glyph_ink_bounds(&glyph_instances[tab_glyph_start..], sw, sh)
    }
}

/// Draw the privilege lock in the danger colour, without ownership decoration.
fn emit_tab_markers(
    quads: &mut Vec<QuadInstance>,
    placement: &TabTitleBlockPlacement,
    palette: &sonicterm_render_model::boundary::ui::ui_tokens::UiPalette,
    alpha: f32,
    surface: (f32, f32),
) {
    if let Some(badge) = placement.badge_rect {
        emit_privilege_badge_quads(quads, badge, palette.danger, alpha, surface);
    }
}

/// Ink and fill of a close icon, premultiplied and linear.
#[derive(Debug, Clone, Copy)]
struct CloseIconColors {
    /// The cross.
    ink: [f32; 4],
    /// The rounded square under it, or `None` at rest.
    fill: Option<[f32; 4]>,
}

/// The colors of `icon`: inactive tab text at rest; active tab text on a soft fill of itself under
/// the pointer; the bar's background on active tab text while held.
fn close_icon_colors(
    icon: CloseIcon,
    inactive_fg: ChromeColor,
    active_fg: ChromeColor,
    bar_bg: [f32; 4],
) -> CloseIconColors {
    let active = chrome_color_to_linear_rgba(active_fg);
    match icon {
        CloseIcon::Rest => {
            CloseIconColors { ink: chrome_color_to_linear_rgba(inactive_fg), fill: None }
        }
        CloseIcon::Hovered => {
            let soft = with_premultiplied_alpha(active, CLOSE_HOVER_FILL_ALPHA);
            CloseIconColors { ink: active, fill: Some(soft) }
        }
        CloseIcon::Held => CloseIconColors { ink: bar_bg, fill: Some(active) },
    }
}

/// Draw the close icon in `square`: its fill, then the laid-out `glyph` moved so that its drawn ink
/// is centered on whole pixels. A font's advance and bearings never move the cross off center.
fn emit_close_icon(
    (quads, glyphs): (&mut Vec<QuadInstance>, &mut Vec<GlyphInstance>),
    mut glyph: ChromeTextLayout,
    square: TabTitleRect,
    colors: CloseIconColors,
    (sw, sh): (f32, f32),
) {
    if let Some(fill) = colors.fill {
        quads.push(QuadInstance::rounded(
            px_to_ndc(square.x, square.y, square.w, square.h, sw, sh),
            fill,
            [square.w, square.h],
            square.w / 6.0,
        ));
    }
    let rects = || {
        let boxes = glyph.missing_boxes.iter().map(|quad| quad.rect);
        glyph.glyphs.iter().map(|instance| instance.rect).chain(boxes)
    };
    let left = rects().map(|rect| rect[0]).fold(f32::INFINITY, f32::min);
    let bottom = rects().map(|rect| rect[1]).fold(f32::INFINITY, f32::min);
    let right = rects().map(|rect| rect[0] + rect[2]).fold(f32::NEG_INFINITY, f32::max);
    let top = rects().map(|rect| rect[1] + rect[3]).fold(f32::NEG_INFINITY, f32::max);
    // NDC spans two units across the surface, and its y axis points up.
    let (px_x, px_y) = (sw * 0.5, sh * 0.5);
    let target_left = (square.x + (square.w - (right - left) * px_x) * 0.5).round();
    let target_top = (square.y + (square.h - (top - bottom) * px_y) * 0.5).round();
    let shift_x = target_left / px_x - 1.0 - left;
    let shift_y = 1.0 - target_top / px_y - top;
    let place = |rect: &mut [f32; 4], color: &mut [f32; 4]| {
        rect[0] += shift_x;
        rect[1] += shift_y;
        *color = colors.ink;
    };
    for instance in &mut glyph.glyphs {
        place(&mut instance.rect, &mut instance.color);
    }
    for quad in &mut glyph.missing_boxes {
        place(&mut quad.rect, &mut quad.color);
    }
    glyphs.append(&mut glyph.glyphs);
    quads.append(&mut glyph.missing_boxes);
}

/// Fade a laid-out title out over the `fade_px` before `end_px`, by the right edge of what it
/// draws, and drop what reaches past `end_px`. Nothing moves and nothing is shaped again.
fn fade_title_before(title: &mut ChromeTextLayout, end_px: f32, fade_px: f32, sw: f32) {
    let faded = |rect: [f32; 4], color: &mut [f32; 4]| {
        let right_px = (rect[0] + rect[2] + 1.0) * 0.5 * sw;
        let kept = ((end_px - right_px) / fade_px).clamp(0.0, 1.0);
        *color = scale_premultiplied_alpha(*color, kept);
        kept > 0.0
    };
    title.glyphs.retain_mut(|glyph| faded(glyph.rect, &mut glyph.color));
    title.missing_boxes.retain_mut(|quad| faded(quad.rect, &mut quad.color));
}

/// Theme ink for the program-status glyph, independent of the tab's own title color.
pub(super) fn status_color(
    marker: sonicterm_render_model::boundary::ui::tabs::StatusMarker,
    theme: &Theme,
) -> ChromeColor {
    use sonicterm_render_model::boundary::ui::tabs::StatusMarker;
    let palette = &theme.colors.ansi;
    let ink = match marker {
        StatusMarker::Working => &palette.blue,
        StatusMarker::Blocked => &palette.yellow,
        StatusMarker::Error => &palette.red,
        StatusMarker::Done => &palette.green,
    };
    hex_to_chrome_color(&ink.0)
}

#[cfg(test)]
#[path = "core_assemble_tabs_tests.rs"]
mod core_assemble_tabs_tests;
