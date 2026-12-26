//! The one-row edit on the Windows CPU presenter: which rows it assembles and which scan lines it
//! rewrites. Everything it cannot bound is assembled and composed whole.
//!
//! The presenter clears a full-width band of scan lines and replays the frame clipped to it, so a
//! row is safe to skip only when its ink stays clear of that band. The CPU compositor snaps glyph
//! edges to whole pixels, so ink can land one scan line outside its record on either side.

use super::*;
use crate::cursor::RecolorBounds;

/// Scan lines a glyph's snapped edge can land outside its outward-rounded ink.
const SNAP_PX: i32 = 1;

/// Whether the change is one edited row, with or without a cursor move, of the only pane: a live
/// primary pane under no overlay, selection, copy mode or hovered link. A scroll at a fixed
/// history length moves content between slots, so it dirties several rows and is not one.
pub(super) fn is_single_row_edit(
    change: ChangeClass,
    previous: Option<&FrameKey>,
    key: &FrameKey,
    panes: &[PlannedPane],
) -> bool {
    !(change.full
        || change.focus
        || change.selection
        || change.scrollbar
        || change.scroll
        || change.tab_band
        || change.status_band)
        && !key.window.overlay_active
        && key.window.copy_mode.is_none()
        && key.window.selection.is_none()
        && key.window.viewport_top_abs.is_none()
        && key.window.hovered_url_cells.is_none()
        && previous.is_some_and(|prior| prior.window.hovered_url_cells.is_none())
        && matches!(panes, [pane] if !pane.is_alt && pane.is_active
            && pane.row_count > 1 && pane.dirty_slots.len() == 1
            && pane.view_top_abs == pane.scrollback_len && pane.full_clip.is_some())
}

/// The scan lines `rect` covers across `surface`, grown by `grow_px` on either side.
fn scan_lines(rect: PixelRect, grow_px: i32, surface: PixelRect) -> Option<PixelRect> {
    let height_px = rect.h.saturating_add(2 * grow_px as u32);
    let top_px = rect.y.saturating_sub(grow_px);
    PixelRect { x: surface.x, y: top_px, w: surface.w, h: height_px }.intersect(surface)
}

/// The scan lines whose rows an edit bounded by `strip` assembles: the band it is expected to
/// rewrite and the line beyond each edge a skipped row could still draw on. `None` assembles every
/// row, when some clean row's ink is unknown or the lines cover the surface.
pub(super) fn reach(
    strip: PixelRect,
    panes: &[PlannedPane],
    surface: PixelRect,
) -> Option<PixelRect> {
    scan_lines(strip, 2 * SNAP_PX, surface)
        .filter(|lines| *lines != surface && panes.iter().all(records_complete))
}

/// What one assembly pass knows about the retained CPU frame and the rows it staged.
pub(crate) struct SoftwareEvidence<'pass> {
    /// Committed records of the presented frame and this pass's staged ones.
    pub row_ink: &'pass crate::row_ink::RowInkTable,
    /// The retained buffer fits the surface, was composed with this atlas, and neither it nor this
    /// pass drew a missing glyph or moved tab-title ink.
    pub certified: bool,
    /// The cursor recolors of the presented frame and of this pass.
    pub recolors: [RecolorBounds; 2],
}

impl FramePlan {
    /// The scan lines the CPU presenter may rewrite for this assembled one-row edit, covering the
    /// planned strip, the edited row's old and new ink and both cursor recolors, padded for pixel
    /// snapping. `None` when the evidence does not bound the edit or a row this plan did not emit
    /// can draw on those lines: a partial plan must then be assembled whole, and a full one
    /// composed whole. A partial plan's damage becomes the band.
    pub(crate) fn software_rows(
        &mut self,
        evidence: SoftwareEvidence<'_>,
    ) -> Option<std::ops::Range<u32>> {
        let mut damage = self.software_damage.filter(|_| evidence.certified)?;
        let pane = self.panes.first()?;
        let ink = evidence.row_ink.software_edit_ink(
            pane.id,
            pane.view_top_abs,
            *pane.dirty_slots.first()?,
            &pane.emit_rows,
            &pane.row_ink,
        )?;
        damage = crate::row_ink::union_non_empty(damage, ink);
        for bounds in evidence.recolors {
            match bounds {
                RecolorBounds::Empty => {
                    // When: bounds are Empty, the row strip alone covers the cursor.
                }
                RecolorBounds::Rect(rect) => damage = damage.union(rect),
                RecolorBounds::Unbounded => {
                    // When: bounds are Unbounded, ink could escape the cursor row, so repaint all pixels.
                    return None;
                }
            }
        }
        let band = scan_lines(damage, SNAP_PX, self.surface)?;
        let drawable = scan_lines(band, SNAP_PX, self.surface)?;
        if band.h >= self.surface.h || self.reaches_unemitted_ink(drawable) {
            // When: the band covers the surface or `reaches_unemitted_ink`, clipping saves nothing or loses ink.
            return None;
        }
        if self.mode == RenderMode::Partial {
            // The frame rewrites exactly this band, whatever strip the plan started from.
            self.damage = band;
            self.damage_parts.clear();
            self.damage_parts.push(band);
        }
        Some(band.y as u32..band.bottom() as u32)
    }

    /// Give up the edit's narrow plan before assembly: every row is assembled and every pixel
    /// composed. Inline images need it, since a placement can depend on unrelated rows.
    pub(crate) fn abandon_software_edit(&mut self) {
        if self.software_damage.take().is_some() {
            self.force_full();
            self.damage = self.surface;
            self.damage_parts.clear();
            self.damage_parts.push(self.surface);
        }
    }
}

#[cfg(test)]
#[path = "frame_plan_software_tests.rs"]
mod frame_plan_software_tests;
