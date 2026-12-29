//! Which frames the Windows CPU presenter may bound, and the area of its retained buffer they
//! rewrite. Everything it cannot bound is assembled and composed whole.
//!
//! The planner decides what a change damages and which rows it assembles by the hardware path's
//! rules. The presenter then clears one rectangle and replays the frame clipped to it, so a row is
//! safe to skip only when its ink stays clear of that rectangle. The CPU compositor snaps glyph
//! edges to whole pixels, so ink can land one pixel outside its record on any side.

use super::*;

/// Pixels a glyph's snapped edge can land outside its outward-rounded ink.
const SNAP_PX: i32 = 1;

/// `rect` grown by `grow_px` on every side, within `surface`.
fn grown(rect: PixelRect, grow_px: i32, surface: PixelRect) -> Option<PixelRect> {
    PixelRect {
        x: rect.x.saturating_sub(grow_px),
        y: rect.y.saturating_sub(grow_px),
        w: rect.w.saturating_add(2 * grow_px as u32),
        h: rect.h.saturating_add(2 * grow_px as u32),
    }
    .intersect(surface)
}

/// Whether the CPU presenter takes a partial plan for `change`: edited rows, panes that scrolled
/// with live output, the cursor, or text composed at it, while nothing else is drawn over the rows.
/// Every other class repaints whole.
pub(super) fn may_narrow(change: ChangeClass, previous: &FrameKey, key: &FrameKey) -> bool {
    !(change.full
        || change.focus
        || change.selection
        || change.scrollbar
        || change.tab_band
        || change.status_band)
        && [previous, key]
            .into_iter()
            .all(|side| !side.overlay_unbounded() && scroll::is_unmarked(&side.window))
}

/// Damage what is known of composed text before it is laid out: all that the presented frame drew
/// of it, and the cursor's cell in either frame, where the text starts and where the cursor rests
/// without it. [`FramePlan::software_area`] adds what this frame draws.
pub(super) fn add_preedit_damage(
    dirt: &mut DamageParts,
    keys: [&FrameKey; 2],
    panes: &[PlannedPane],
    previous_ink: RecolorBounds,
    geometry: DamageGeometry,
) {
    let surface = geometry.surface;
    let cells = keys.map(|key| key.window.preedit);
    for cell in cells.into_iter().flatten() {
        // The cell of a pane that is not planned cannot be located.
        dirt.add_clipped(cursor_cell_rect(panes, cell, geometry).unwrap_or(surface), surface);
    }
    if let Some(ink) = resolve_recolor(previous_ink, None, surface) {
        dirt.add_clipped(ink, surface);
    }
}

/// The line this frame's composed text is drawn on, across the surface because the text can run
/// past its pane. Where the text ends is known only once the rows are assembled, so every row with
/// ink on the line is assembled for it.
pub(super) fn preedit_reach(
    key: &FrameKey,
    panes: &[PlannedPane],
    geometry: DamageGeometry,
) -> Option<PixelRect> {
    let cell = cursor_cell_rect(panes, key.window.preedit?, geometry)?;
    let line = PixelRect { x: geometry.surface.x, w: geometry.surface.w, ..cell };
    grown(line, geometry.vertical_ink_pad.max(0.0).ceil() as i32, geometry.surface)
}

/// The pixels whose rows a frame damaging `damage` assembles: the area it is expected to rewrite and
/// the pixel beyond each edge a skipped row could still draw on.
pub(super) fn reach(damage: PixelRect, surface: PixelRect) -> Option<PixelRect> {
    grown(damage, 2 * SNAP_PX, surface)
}

/// What one assembly pass knows about the retained CPU frame and the rows it staged.
#[cfg(any(windows, test))]
pub(crate) struct SoftwareEvidence<'pass> {
    /// Committed records of the presented frame and this pass's staged ones.
    pub row_ink: &'pass crate::row_ink::RowInkTable,
    /// The retained buffer fits the surface, was composed with this atlas, and neither it nor this
    /// pass drew a missing glyph or moved tab-title ink.
    pub certified: bool,
    /// The cursor recolors, then the composed text, of the presented frame and of this pass.
    pub drawn: [RecolorBounds; 4],
}

#[cfg(any(windows, test))]
impl FramePlan {
    /// The pixels the CPU presenter may rewrite for this assembled pass: the planned damage, what
    /// every changed row draws now, both cursor recolors and both composed texts, padded for pixel
    /// snapping. `None` when
    /// the evidence does not bound the change or a row this plan did not emit can draw there: a
    /// partial plan must then be assembled whole, and a full one composed whole. A partial plan's
    /// damage becomes the area.
    pub(crate) fn software_area(&mut self, evidence: SoftwareEvidence<'_>) -> Option<PixelRect> {
        let mut damage = self.software_damage.filter(|_| evidence.certified)?;
        let changed = |pane_id, slot| self.row_changed(pane_id, slot);
        if !evidence.row_ink.clean_rows_match(changed) {
            // When: clean_rows_match fails, a row without dirt draws other ink, so dirt bounds nothing.
            return None;
        }
        if let Some(ink) = evidence.row_ink.staged_extent(changed) {
            // A changed row can draw past the damage planned for it.
            damage = crate::row_ink::union_non_empty(damage, ink);
        }
        for bounds in evidence.drawn {
            match bounds {
                RecolorBounds::Empty => {
                    // When: bounds are Empty, nothing was drawn there.
                }
                RecolorBounds::Rect(rect) => damage = damage.union(rect),
                RecolorBounds::Unbounded => {
                    // When: bounds are Unbounded, ink could land anywhere, so repaint all pixels.
                    return None;
                }
            }
        }
        let area = grown(damage, SNAP_PX, self.surface)?;
        if self.mode == RenderMode::Partial {
            // When: mode is Partial, only emitted rows can be redrawn, so the area must miss all others.
            let drawable = grown(area, SNAP_PX, self.surface)?;
            if self.reaches_unemitted_ink(drawable) {
                // When: `reaches_unemitted_ink` holds, clearing the area would lose a skipped row's ink.
                return None;
            }
            // The frame rewrites exactly this area, whatever damage the plan started from.
            self.damage = area;
            self.damage_parts.clear();
            self.damage_parts.push(area);
        }
        Some(area)
    }
}

#[cfg(test)]
#[path = "frame_plan_software_tests.rs"]
mod frame_plan_software_tests;
