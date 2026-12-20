//! Decorations responsibilities of the renderer, preserving its single owner.

use super::*;

/// Emit a pane's scrollbar (track + thumb) into `quads_overlay` using the
/// shared geometry model. No-op when the pane has nothing to scroll, the
/// mode is `Never`, or `alpha` is at or below the emit floor.
/// Returns the number of quads emitted (for tests).
///
/// `alpha` in `[0.0, 1.0]` scales both track + thumb tint alphas; the
/// caller (app loop) feeds the lerped per-pane fade value from
/// `sonicterm_app::app::scrollbar_visibility::tick`.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn emit_pane_scrollbar(
    quads_overlay: &mut Vec<QuadInstance>,
    pane_rect: PaneRect,
    viewport_rows: u16,
    total_rows: u64,
    view_top: u64,
    mode: sonicterm_render_model::boundary::cfg::config::ScrollbarMode,
    theme: &Theme,
    sw: f32,
    sh: f32,
    alpha: f32,
    scale: f32,
) -> usize {
    if alpha <= sonicterm_render_model::boundary::ui::scrollbar::ALPHA_EMIT_FLOOR {
        // When: `alpha` is at the fade floor where the bar is invisible —
        // emitting costs two quads per pane per frame for unseeable pixels.
        return 0;
    }
    let alpha = alpha.clamp(0.0, 1.0);
    // The planner damages the same track, so drawing and damage cannot diverge.
    let Some(geom) = crate::frame_plan::pane_scrollbar_geometry(
        pane_rect,
        viewport_rows,
        total_rows,
        view_top,
        mode,
        scale,
    ) else {
        // When: `scrollbar::compute` yields None — nothing beyond the viewport
        // to scroll, or mode is `Never`. No track or thumb to place.
        return 0;
    };
    let fg_hex = theme.colors.foreground.0.as_str();
    let track_color = scrollbar_tint(fg_hex, 0.10 * alpha);
    let thumb_color = scrollbar_tint(fg_hex, 0.30 * alpha);
    quads_overlay.push(QuadInstance::sharp(
        px_to_ndc(
            geom.track_rect.x,
            geom.track_rect.y,
            geom.track_rect.w,
            geom.track_rect.h,
            sw,
            sh,
        ),
        track_color,
    ));
    quads_overlay.push(QuadInstance::sharp(
        px_to_ndc(
            geom.thumb_rect.x,
            geom.thumb_rect.y,
            geom.thumb_rect.w,
            geom.thumb_rect.h,
            sw,
            sh,
        ),
        thumb_color,
    ));
    2
}

/// Stream interior seams in pane-pair order, without storing a frame's splitter list.
pub(super) fn splitter_rects_from_panes(
    pane_rects: &[(u64, PaneRect)],
    thickness: f32,
) -> impl IntoIterator<Item = SplitterRect> + '_ {
    let thickness = thickness.max(0.0);
    let eps = 0.5_f32;

    pane_rects.iter().enumerate().flat_map(move |(index, (_, first))| {
        // Visit each unordered pair once. Test both axes independently, vertical first.
        pane_rects[index + 1..].iter().flat_map(move |(_, second)| {
            let top = first.y.max(second.y);
            let bottom = (first.y + first.h).min(second.y + second.h);
            let left = first.x.max(second.x);
            let right = (first.x + first.w).min(second.x + second.w);
            // Contact tolerates half a pixel, but a shared span must exceed it.
            let vertical_overlap = top < bottom - eps;
            let vertical = if vertical_overlap && ((first.x + first.w) - second.x).abs() <= eps {
                Some(second.x)
            } else if vertical_overlap && ((second.x + second.w) - first.x).abs() <= eps {
                // When: second ends at first's left edge, center the seam on first.x.
                Some(first.x)
            } else {
                // When: vertical_overlap or edge contact is absent, no vertical seam belongs to this pair.
                None
            };
            let horizontal_overlap = left < right - eps;
            let horizontal = if horizontal_overlap && ((first.y + first.h) - second.y).abs() <= eps
            {
                Some(second.y)
            } else if horizontal_overlap && ((second.y + second.h) - first.y).abs() <= eps {
                // When: second ends at first's top edge, center the seam on first.y.
                Some(first.y)
            } else {
                // When: horizontal_overlap or edge contact is absent, no horizontal seam belongs to this pair.
                None
            };
            vertical
                .map(|edge| SplitterRect {
                    axis: SplitAxis::Vertical,
                    rect: PaneRect::new(edge - thickness * 0.5, top, thickness, bottom - top),
                })
                .into_iter()
                .chain(horizontal.map(|edge| SplitterRect {
                    axis: SplitAxis::Horizontal,
                    rect: PaneRect::new(left, edge - thickness * 0.5, right - left, thickness),
                }))
        })
    })
}

pub(super) fn emit_broadcast_borders(
    quads_overlay: &mut Vec<QuadInstance>,
    pane_rects: &[(u64, PaneRect)],
    participants: &[u64],
    warning: [f32; 4],
    sw: f32,
    sh: f32,
) {
    for (id, r) in pane_rects {
        if !participants.contains(id) || r.w <= 0.0 || r.h <= 0.0 {
            // When: id is not a participant or r has no area, no safety edge belongs in this pane.
            continue;
        }
        // Physical-pixel edges stay thin regardless of font size and cannot overlap on tiny panes.
        let t = 2.0_f32.min(r.w / 2.0).min(r.h / 2.0);
        for rect in [
            PaneRect::new(r.x, r.y, r.w, t),
            PaneRect::new(r.x, r.y + r.h - t, r.w, t),
            PaneRect::new(r.x, r.y + t, t, r.h - 2.0 * t),
            PaneRect::new(r.x + r.w - t, r.y + t, t, r.h - 2.0 * t),
        ] {
            quads_overlay.push(QuadInstance::sharp(
                px_to_ndc(rect.x, rect.y, rect.w, rect.h, sw, sh),
                warning,
            ));
        }
    }
}

pub(super) fn fold_u64_to_u32(value: u64) -> u32 {
    ((value >> 32) as u32) ^ (value as u32)
}

pub(super) fn underline_key(cell: &Cell) -> Option<(UnderlineStyle, Color)> {
    cell.flags
        .contains(CellFlags::UNDERLINE)
        .then(|| (cell.underline_style(), cell.underline_color().unwrap_or(cell.fg)))
}

/// The decoration color of an SGR 9 `cell`: the foreground its glyph draws with under `colors`
/// (inverse and dim applied, `default` for a default foreground), so the bar is never lost in the
/// cell's own fill; SGR 58 colors only underlines. `None` for a cell that is not struck through.
pub(super) fn strikethrough_key<'frame>(
    cell: &Cell,
    colors: impl Into<PaneColors<'frame>>,
    default: ChromeColor,
) -> Option<Color> {
    if !cell.flags.contains(CellFlags::STRIKETHROUGH) {
        // When: the cell is not struck through, it needs no drawn color, so no other cell pays for
        // the resolution.
        return None;
    }
    let drawn = cell_fg(cell, colors, default);
    Some(Color::Rgb(drawn.r, drawn.g, drawn.b))
}

/// Push one strikethrough bar `thickness` tall across `width` pixels from `left`, centred on the
/// middle of the cell row whose top is `top` and height `cell_h`, in `color`; nothing for an empty
/// span.
#[allow(clippy::too_many_arguments)]
pub(super) fn push_strikethrough_quad(
    out: &mut Vec<QuadInstance>,
    left: f32,
    top: f32,
    width: f32,
    cell_h: f32,
    thickness: f32,
    surface_w: f32,
    surface_h: f32,
    color: [f32; 4],
) {
    if width <= 0.0 {
        // When: `width` is not positive, the span covers no pixels.
        return;
    }
    let bar_top = top + (cell_h - thickness) * 0.5;
    out.push(QuadInstance::sharp(
        px_to_ndc(left, bar_top, width, thickness, surface_w, surface_h),
        color,
    ));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_underline_quads(
    out: &mut Vec<QuadInstance>,
    style: UnderlineStyle,
    x: f32,
    y: f32,
    w: f32,
    cell_h: f32,
    thickness: f32,
    sw: f32,
    sh: f32,
    color: [f32; 4],
) {
    if w <= 0.0 {
        // When: `w <= 0.0` — an empty or inverted span, which would emit a
        // quad with no area.
        return;
    }
    let bottom_y = y + cell_h - thickness;
    match style {
        UnderlineStyle::Single => {
            out.push(QuadInstance::sharp(px_to_ndc(x, bottom_y, w, thickness, sw, sh), color));
        }
        UnderlineStyle::Double => {
            let gap = thickness.max(1.0);
            let y1 = (bottom_y - gap - thickness).max(y);
            out.push(QuadInstance::sharp(px_to_ndc(x, y1, w, thickness, sw, sh), color));
            out.push(QuadInstance::sharp(px_to_ndc(x, bottom_y, w, thickness, sw, sh), color));
        }
        UnderlineStyle::Dotted => {
            let dot = (thickness * 1.6).max(1.0);
            let step = dot * 2.0;
            let mut dx = 0.0;
            while dx < w {
                let size = dot.min(w - dx);
                out.push(QuadInstance::rounded(
                    px_to_ndc(x + dx, bottom_y, size, dot, sw, sh),
                    color,
                    [size, dot],
                    dot * 0.5,
                ));
                dx += step;
            }
        }
        UnderlineStyle::Dashed => {
            let dash = (thickness * 4.0).max(4.0);
            let gap = (thickness * 2.0).max(2.0);
            let mut dx = 0.0;
            while dx < w {
                let len = dash.min(w - dx);
                out.push(QuadInstance::sharp(
                    px_to_ndc(x + dx, bottom_y, len, thickness, sw, sh),
                    color,
                ));
                dx += dash + gap;
            }
        }
        UnderlineStyle::Curly => {
            let amp = (thickness * 1.4).max(1.0);
            let step = (thickness * 4.0).max(4.0);
            let mid_y = y + cell_h - thickness - amp;
            let mut sx = x;
            let mut up = true;
            while sx < x + w {
                let ex = (sx + step).min(x + w);
                // When: up flips once per segment, so each curl stroke starts where the previous ended and the row reads as one wave, not dashes.
                let sy = if up { mid_y + amp } else { mid_y - amp };
                // When: up drives the end point to the opposite side of mid_y, giving this segment the inverse slope of its neighbour.
                let ey = if up { mid_y - amp } else { mid_y + amp };
                push_line_segment_px(out, sx, sy, ex, ey, thickness, sw, sh, color);
                sx = ex;
                up = !up;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_line_segment_px(
    out: &mut Vec<QuadInstance>,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    thickness: f32,
    sw: f32,
    sh: f32,
    color: [f32; 4],
) {
    let pad = thickness * 0.5 + 1.0;
    let x0 = ax.min(bx) - pad;
    let y0 = ay.min(by) - pad;
    let x1 = ax.max(bx) + pad;
    let y1 = ay.max(by) + pad;
    let w = (x1 - x0).max(1.0);
    let h = (y1 - y0).max(1.0);
    let cx = x0 + w * 0.5;
    let cy = y0 + h * 0.5;
    out.push(QuadInstance::line(
        px_to_ndc(x0, y0, w, h, sw, sh),
        color,
        [w, h],
        [ax - cx, ay - cy],
        [bx - cx, by - cy],
        thickness,
    ));
}

// `terminal_font_attrs` re-export removed. It returned
// `legacy chrome attrs` which carried per-span family/weight; the
// chrome-text path replaces it with `ChromeAttrs { bold, italic }`
// constructed per-span at the call site. Downstream callers
// (`sonicterm-ui::tab_spans`) build `(text, ChromeColor, ChromeAttrs)`
// span tuples directly. The grid/chrome shape calls reach the loaded
// wezterm font via `FontStack::default_font()` — there is no per-span
// font attribute layer in this path.

/// Walk the grid and collect runs of contiguous cells that share a hyperlink
/// id, per row. Wide-cell continuations don't break a run (they inherit the
/// lead cell's hyperlink). Returns `(row, col_start, col_end_inclusive)`.
#[doc(hidden)]
pub fn collect_hyperlink_runs(grid: &Grid) -> Vec<(u16, u16, u16)> {
    let mut runs = Vec::new();
    for r in 0..grid.rows {
        let row = grid.row(r);
        let mut start: Option<u16> = None;
        let mut current: Option<sonicterm_render_model::boundary::grid::hyperlink::HyperlinkId> =
            None;
        let mut last_col: u16 = 0;
        for (col, cell) in row.iter().enumerate() {
            if cell.flags.contains(CellFlags::WIDE_CONT) {
                // When: WIDE_CONT marks the trailing half of a wide cell, which inherits the lead cell's hyperlink, so it extends the run instead of breaking it.
                if start.is_some() {
                    last_col = col as u16;
                }
                continue;
            }
            match (cell.hyperlink(), current) {
                (Some(hid), Some(cur)) if hid == cur => {
                    last_col = col as u16;
                }
                (Some(hid), _) => {
                    if let (Some(s), Some(_)) = (start, current) {
                        runs.push((r, s, last_col));
                    }
                    start = Some(col as u16);
                    current = Some(hid);
                    last_col = col as u16;
                }
                (None, Some(_)) => {
                    if let Some(s) = start.take() {
                        runs.push((r, s, last_col));
                    }
                    current = None;
                }
                (None, None) => {
                    // When: the cell carries no hyperlink and current is unset, there is no run to open or close, so the walk just advances.
                }
            }
        }
        if let (Some(s), Some(_)) = (start, current) {
            runs.push((r, s, last_col));
        }
    }
    runs
}

/// Stable fingerprint of a tab's command chrome: the status kind and the badge drawn for it at
/// `now` on a tab whose activity is `is_active`. It changes only when the drawn badge appears,
/// changes or disappears, or when the status kind changes, never on an undrawn elapsed second.
#[doc(hidden)]
pub fn command_status_hash(
    status: &sonicterm_render_model::boundary::ui::tabs::CommandStatus,
    now: Instant,
    is_active: bool,
) -> u64 {
    use sonicterm_render_model::boundary::ui::tabs::CommandStatus;
    use std::hash::{Hash, Hasher};
    // The kind keeps Idle and an unbadged running tab apart; `exit` picks the drawn mark.
    let kind: u8 = match status {
        CommandStatus::Idle => 0,
        CommandStatus::Running(_) => 1,
        CommandStatus::Done { .. } => 2,
    };
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    kind.hash(&mut hash);
    status.clone().badge(now, is_active).hash(&mut hash);
    hash.finish()
}

/// Compute the per-row selection quad rects (in physical pixels) that the
/// renderer would emit for `sel` against a grid of `rows` × `cols`, anchored
/// at `(origin_x, origin_y)` with `cell_w × cell_h` cells.
///
/// Pure helper, no clipping applied — pair with [`clip_rect_to_pane`] before
/// pushing to the GPU. Exposed so integration tests can verify the
/// pre-clip / post-clip relationship without standing up a real surface.
///
/// Each returned tuple is `(x, y, w, h)` in physical pixels.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn selection_quad_rects(
    sel: &sonicterm_render_model::boundary::ui::selection::Selection,
    view_top_abs: u64,
    rows: u16,
    cols: u16,
    origin_x: f32,
    origin_y: f32,
    cell_w: f32,
    cell_h: f32,
    snapped_cell_x: &[f32],
) -> Vec<(f32, f32, f32, f32)> {
    selection_rect_iter(
        sel,
        view_top_abs,
        (rows, cols),
        (origin_x, origin_y),
        (cell_w, cell_h),
        snapped_cell_x,
    )
    .collect()
}

/// Yield unclipped highlights in viewport order, at most one per visible selection row.
pub(crate) fn selection_rect_iter<'edges>(
    sel: &Selection,
    view_top_abs: u64,
    (rows, cols): (u16, u16),
    (origin_x, origin_y): (f32, f32),
    (cell_w, cell_h): (f32, f32),
    snapped_cell_x: &'edges [f32],
) -> impl Iterator<Item = (f32, f32, f32, f32)> + 'edges {
    let (start, end) = sel.normalized();
    // Bound the walk to the viewport, but keep the true endpoints for partial first and last rows.
    let visible = (!sel.is_empty() && rows != 0).then(|| {
        let bottom = view_top_abs.saturating_add(u64::from(rows - 1));
        start.0.max(view_top_abs)..=end.0.min(bottom)
    });
    visible.into_iter().flatten().filter_map(move |absolute| {
        let slot = (absolute - view_top_abs) as u16;
        let first = if absolute == start.0 {
            start.1
        } else {
            // When: absolute is past start, the selection continues from the left edge.
            0
        };
        let last = if absolute == end.0 {
            // Leave a drag past the last column to the pane clip, not an early grid clamp.
            end.1
        } else {
            // When: absolute precedes end, the highlight extends to the last column.
            cols.saturating_sub(1)
        };
        if last < first {
            // When: last precedes first, this row has no span and subtracting first could wrap.
            return None;
        }
        let exclusive = last.saturating_add(1);
        let (left, width) = if snapped_cell_x.is_empty() {
            (origin_x + f32::from(first) * cell_w, f32::from(exclusive - first) * cell_w)
        } else {
            // When: snapped_cell_x has edges, use the glyphs' exact pixel boundaries at fractional DPI.
            let cache_end = usize::from(exclusive).min(snapped_cell_x.len() - 1);
            let first = usize::from(first);
            if cache_end <= first {
                // When: cache_end cannot reach beyond first, no positive span fits the edge cache.
                return None;
            }
            let left = snapped_cell_x[first];
            (left, snapped_cell_x[cache_end] - left)
        };
        let top = origin_y + f32::from(slot) * cell_h;
        Some((left, top, width, cell_h))
    })
}

/// Clip a quad rect (in physical pixels) to the active pane's bounding box.
/// Returns `None` if the rect is entirely outside the pane.
///
/// Selection / cursor / overlay quads are anchored to the active pane's
/// origin and can extend past its right or bottom edge when the user drags
/// beyond the pane (or the cursor temporarily sits outside the grid bounds
/// due to a resize race). Pushing the unclipped quad would paint into the
/// neighbouring pane in a split layout — see the regression test for
/// the split-right drag-select bug.
#[doc(hidden)]
pub fn clip_rect_to_pane(
    rect: (f32, f32, f32, f32),
    pane_x: f32,
    pane_y: f32,
    pane_w: f32,
    pane_h: f32,
) -> Option<(f32, f32, f32, f32)> {
    let (x, y, w, h) = rect;
    let clipped_x = x.max(pane_x);
    let clipped_right = (x + w).min(pane_x + pane_w);
    let clipped_y = y.max(pane_y);
    let clipped_bottom = (y + h).min(pane_y + pane_h);
    let clipped_w = clipped_right - clipped_x;
    let clipped_h = clipped_bottom - clipped_y;
    if clipped_w > 0.0 && clipped_h > 0.0 {
        Some((clipped_x, clipped_y, clipped_w, clipped_h))
    } else {
        // When: clipped_w or clipped_h collapses to zero, the rect lies wholly outside the pane; returning nothing keeps it out of the neighbour's tile.
        None
    }
}

#[cfg(test)]
#[path = "core_decorations_tests.rs"]
mod core_decorations_tests;
