//! Panes that scrolled while following live output: which of them repaint alone, and what for.
//!
//! A scroll moves every row of one pane and no pixel of another, so the frame damages that pane's
//! rectangle and everything its rows drew outside it, before and after the scroll. The rest of the
//! partial plan is unchanged: other panes emit their dirty rows and the rows this damage reaches.

use super::*;

/// Mark the panes that scrolled when the frame may repaint them alone; otherwise turn the scroll
/// into a full change. It may only when nothing drawn over or anchored to scrolled rows exists
/// (an overlay, selection, copy mode, hovered link or inline image), every scrolled pane's
/// previous ink is known, and some drawn pane stands still, whose pixels are worth keeping.
pub(super) fn settle_scroll(
    change: &mut ChangeClass,
    previous: Option<&FrameKey>,
    key: &FrameKey,
    panes: &mut [PlannedPane],
) {
    let plain = |window: &WindowIdentity| {
        !window.overlay_active
            && window.selection.is_none()
            && window.copy_mode.is_none()
            && window.hovered_url_cells.is_none()
            && window.viewport_top_abs.is_none()
    };
    let Some(previous) = previous.filter(|previous| {
        !change.full && !key.degraded && plain(&previous.window) && plain(&key.window)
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
        bounded &= !pane.scrolled || (drawn && pane.scroll_ink.is_some());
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

/// Damage each scrolled pane's rectangle and the ink its rows last presented, which can overhang it.
pub(super) fn add_scroll_damage(dirt: &mut DamageParts, panes: &[PlannedPane], surface: PixelRect) {
    for pane in panes.iter().filter(|pane| pane.scrolled) {
        for rect in [Some(pane.full_rect), pane.scroll_ink].into_iter().flatten() {
            dirt.add_clipped(rect, surface);
        }
    }
}

impl FramePlan {
    /// Widen the damage by what this pass drew for scrolled panes: a new row's glyph can overhang
    /// the pane as an old one could. The partial plan then checks the widened damage against the
    /// rows it did not emit, as it does for the recolors.
    pub(crate) fn widen_for_scroll_ink(&mut self, row_ink: &crate::row_ink::RowInkTable) {
        for index in 0..self.panes.len() {
            let pane = &self.panes[index];
            if !pane.scrolled {
                // When: the pane did not scroll, its dirty rows were damaged when planned.
                continue;
            }
            if let Some(rect) = row_ink.staged_extent(pane.id) {
                self.add_damage(rect);
            }
        }
    }
}

#[cfg(test)]
#[path = "frame_plan_scroll_tests.rs"]
mod frame_plan_scroll_tests;
