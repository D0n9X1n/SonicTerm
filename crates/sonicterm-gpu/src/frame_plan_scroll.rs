//! Panes that scrolled while following live output: which of them repaint alone, and what for.
//!
//! A scroll moves every row of one pane and no pixel of another, so the frame damages that pane's
//! rectangle and everything its rows drew outside it, before and after the scroll. Every other
//! changed row's ink is damaged the same way, since it can overhang its pane too. The rest of the
//! partial plan is unchanged: other panes emit their dirty rows and the rows this damage reaches.

use super::*;

/// Whether nothing is drawn over the rows or anchored to them: no overlay, selection, copy mode,
/// hovered link or scrolled-back active view.
fn is_plain(window: &WindowIdentity) -> bool {
    !window.overlay_active && is_unmarked(window)
}

/// Whether nothing but an overlay can be drawn over the rows or anchored to them.
pub(super) fn is_unmarked(window: &WindowIdentity) -> bool {
    window.selection.is_none()
        && window.copy_mode.is_none()
        && window.hovered_url_cells.is_none()
        && window.viewport_top_abs.is_none()
}

/// Mark the panes that scrolled when the frame may repaint them alone; otherwise turn the scroll
/// into a full change. It may only when the presenter `narrows` at all, nothing drawn over or anchored to scrolled rows exists
/// (an overlay, selection, copy mode, hovered link or inline image), every scrolled pane's
/// previous ink is known, and some drawn pane stands still, whose pixels are worth keeping.
pub(super) fn settle_scroll(
    change: &mut ChangeClass,
    previous: Option<&FrameKey>,
    key: &FrameKey,
    panes: &mut [PlannedPane],
    narrows: bool,
) {
    let Some(previous) = previous.filter(|previous| {
        !change.full && narrows && is_plain(&previous.window) && is_plain(&key.window)
    }) else {
        // When: `previous` is absent or not plain, a repaint of the pane alone could leave stale pixels.
        *change = ChangeClass { full: true, scroll: false, ..*change };
        return;
    };
    let mut bounded = true;
    let mut still = false;
    for ((before, after), pane) in previous.panes.iter().zip(&key.panes).zip(panes.iter_mut()) {
        pane.scrolled = after.classify(before).scroll;
        let drawn = pane.full_clip.is_some();
        bounded &= !pane.scrolled || (drawn && pane.prior_ink.is_some());
        still |= !pane.scrolled && drawn;
    }
    if !(bounded && still) {
        // Old ink is unknown or no pane's pixels can be kept.
        for pane in panes {
            pane.scrolled = false;
        }
        *change = ChangeClass { full: true, scroll: false, ..*change };
    }
}

/// Damage each scrolled pane's rectangle, and the ink every changed row last presented. A dirty
/// row's own strip stops at its pane, but its glyphs can overhang into the next one.
pub(super) fn add_changed_damage(
    dirt: &mut DamageParts,
    panes: &[PlannedPane],
    surface: PixelRect,
) {
    for pane in panes.iter().filter(|pane| pane.full_clip.is_some()) {
        if pane.scrolled {
            dirt.add_clipped(pane.full_rect, surface);
        }
        if let Some(ink) = pane.prior_ink.filter(|_| !pane.dirty_slots.is_empty()) {
            dirt.add_clipped(ink, surface);
        }
    }
}

impl FramePlan {
    /// Widen the damage by what this pass drew for changed rows, those of a scrolled pane and those
    /// without a valid record: a new glyph can overhang the pane as an old one could. The partial
    /// plan then checks the widened damage against the rows it did not emit, as for the recolors.
    pub(crate) fn widen_for_changed_ink(&mut self, row_ink: &crate::row_ink::RowInkTable) {
        if self.mode == RenderMode::Noop || self.key.degraded || self.damage == self.surface {
            // When: `mode` is Noop, the path is degraded or damage covers the surface, no wider damage is read.
            return;
        }
        if let Some(rect) = row_ink.staged_extent(|pane_id, slot| self.row_changed(pane_id, slot)) {
            self.add_damage(rect);
        }
    }

    /// Whether `slot` of pane `pane_id` shows other content than the last presented frame did: the
    /// pane scrolled, or the slot has no valid record.
    pub(super) fn row_changed(&self, pane_id: u64, slot: u16) -> bool {
        self.panes.iter().find(|pane| pane.id == pane_id).is_some_and(|pane| {
            pane.scrolled || pane.row_ink.get(usize::from(slot)).copied().flatten().is_none()
        })
    }
}

#[cfg(test)]
#[path = "frame_plan_scroll_tests.rs"]
mod frame_plan_scroll_tests;
