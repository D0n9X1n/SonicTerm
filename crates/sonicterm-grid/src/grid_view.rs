//! A viewport shares only the displayed lines. History coordinates and live damage remain distinct.

use super::*;

/// An immutable frame's viewport and the grid state that produced it.
/// Absolute row lookups outside the captured viewport return `None`, even for retained history.
#[derive(Debug)]
pub struct GridView {
    identity: u64,
    cols: u16,
    rows: u16,
    cursor: Pos,
    is_alt: bool,
    view_top_abs: u64,
    scrollback_len: usize,
    scrollback_evicted: u64,
    lines_scrolled: u64,
    budget_trimmed_rows: u64,
    budget_trimmed_at_clear: u64,
    revision: u64,
    content_seq: u64,
    screen_epoch: u64,
    size_generation: u64,
    dirty_generation: u64,
    slots: Vec<ViewSlot>,
}

#[derive(Debug)]
struct ViewSlot {
    line: Arc<Line>,
    content_seq: u64,
    // The planner consumes live dirt even for offscreen rows. Keep these indexed by live row,
    // not by the absolute row of `line`, so the two bounded arrays can use one allocation.
    live_dirty: bool,
    live_dirty_stamp: u64,
}

impl Grid {
    /// Freeze the screen-height range starting at `top`, clamped to the live bottom (`None`).
    /// Promotion changes only storage ownership. No cell, dirty or content stamp is rewritten.
    #[must_use]
    pub fn freeze_view(&mut self, top: Option<u64>) -> GridView {
        let scrollback_len = self.scrollback_len();
        let live = scrollback_len as u64;
        let view_top_abs = top.unwrap_or(live).min(live);
        let mut slots = Vec::with_capacity(usize::from(self.rows));
        for slot in 0..usize::from(self.rows) {
            let abs = view_top_abs + slot as u64;
            // Clamping to live guarantees a full viewport. Visible stamps belong to the slot,
            // not necessarily to its line: row_mut permits assignment of a whole donor line.
            let line = self.freeze_row(abs).expect("a clamped viewport fits the grid");
            let content_seq = match abs.checked_sub(live) {
                Some(row) => self.row_content_seq[row as usize],
                None => line.content_seq(),
            };
            slots.push(ViewSlot {
                line,
                content_seq,
                live_dirty: self.dirty_rows[slot],
                live_dirty_stamp: self.dirty_stamps[slot],
            });
        }
        GridView {
            identity: self.identity,
            cols: self.cols,
            rows: self.rows,
            cursor: self.cursor,
            is_alt: self.is_alt(),
            view_top_abs,
            scrollback_len,
            scrollback_evicted: self.scrollback_evicted(),
            lines_scrolled: self.lines_scrolled(),
            budget_trimmed_rows: self.budget_trimmed_rows(),
            budget_trimmed_at_clear: self.budget_trimmed_at_clear(),
            revision: self.revision(),
            content_seq: self.content_seq(),
            screen_epoch: self.screen_epoch(),
            size_generation: self.size_generation(),
            dirty_generation: self.dirty_generation(),
            slots,
        }
    }
}

impl GridView {
    /// Source grid identity; zero cannot authorize reuse.
    pub fn identity(&self) -> u64 {
        self.identity
    }

    /// Check the source and captured grid state while pairing a fresh view with parser metadata.
    /// This is not a cache key: imported line stamps or saturated counters can rule out reuse
    /// without invalidating a view frozen under the current guard.
    #[must_use]
    pub fn matches_grid(&self, grid: &Grid) -> bool {
        self.identity != 0
            && self.identity == grid.identity
            && self.content_seq == grid.content_seq()
            && self.screen_epoch == grid.screen_epoch()
            && self.size_generation == grid.size_generation()
            && self.scrollback_evicted == grid.scrollback_evicted()
            && self.scrollback_len == grid.scrollback_len()
            && self.revision == grid.revision()
            && self.dirty_generation() == grid.dirty_generation()
            && self.cursor == grid.cursor
            && self.is_alt == grid.is_alt()
            && (self.cols, self.rows) == (grid.cols, grid.rows)
    }

    /// Number of columns in the captured screen.
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Number of displayed rows.
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Cursor position in live-screen coordinates, even when scrolled away.
    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    /// Absolute cursor row at capture, which may lie outside this viewport.
    pub fn cursor_absolute_row(&self) -> u64 {
        self.scrollback_len as u64 + u64::from(self.cursor.row)
    }

    /// Whether the captured screen is the alternate screen.
    pub fn is_alt(&self) -> bool {
        self.is_alt
    }

    /// Clamped absolute row at the top of this viewport.
    pub fn view_top_abs(&self) -> u64 {
        self.view_top_abs
    }

    /// Full retained history depth at capture, not just the displayed history rows.
    pub fn scrollback_len(&self) -> usize {
        self.scrollback_len
    }

    /// History rows evicted by capture time.
    pub fn scrollback_evicted(&self) -> u64 {
        self.scrollback_evicted
    }

    /// Full-screen scroll count used to position inline images.
    pub fn lines_scrolled(&self) -> u64 {
        self.lines_scrolled
    }

    /// Rows trimmed by the retained-byte budget.
    pub fn budget_trimmed_rows(&self) -> u64 {
        self.budget_trimmed_rows
    }

    /// Budget-trim count acknowledged by the last scrollback clear.
    pub fn budget_trimmed_at_clear(&self) -> u64 {
        self.budget_trimmed_at_clear
    }

    /// Coarse revision of the rendered terminal state.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Latest cell-content change sequence at capture.
    pub fn content_seq(&self) -> u64 {
        self.content_seq
    }

    /// Active screen incarnation at capture.
    pub fn screen_epoch(&self) -> u64 {
        self.screen_epoch
    }

    /// Bounded grid resize generation at capture.
    pub fn size_generation(&self) -> u64 {
        self.size_generation
    }

    /// Latest dirty-bit write at capture, for generation-bounded acknowledgement.
    pub fn dirty_generation(&self) -> u64 {
        self.dirty_generation
    }

    /// Dirty live row indices, including dirt scrolled outside the viewport.
    pub fn dirty_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.slots.iter().enumerate().filter_map(|(row, slot)| slot.live_dirty.then_some(row))
    }

    /// Whether a live screen row was dirty at capture.
    pub fn is_row_dirty(&self, row: u16) -> bool {
        self.slots.get(usize::from(row)).is_some_and(|slot| slot.live_dirty)
    }

    /// Map a displayed slot to a scrollback-absolute row, rejecting slots past the bottom.
    pub fn slot_abs(&self, slot: u16) -> Option<u64> {
        (slot < self.rows).then_some(self.view_top_abs + u64::from(slot))
    }

    /// Last dirty write for the displayed live row. History has no live dirty slot.
    pub fn slot_dirty_stamp(&self, slot: u16) -> Option<u64> {
        let row = self.slot_abs(slot)?.checked_sub(self.scrollback_len as u64)?;
        Some(self.slots[row as usize].live_dirty_stamp)
    }

    fn slot_at_abs(&self, abs: u64) -> Option<&ViewSlot> {
        self.slots.get(usize::try_from(abs.checked_sub(self.view_top_abs)?).ok()?)
    }

    /// Borrow a displayed row in the captured grid's absolute coordinates.
    pub fn row_at_abs(&self, abs: u64) -> Option<&Row> {
        self.slot_at_abs(abs).map(|slot| slot.line.as_ref())
    }

    /// Content sequence of the displayed absolute row, or `None` outside the view.
    pub fn row_content_seq_at_abs(&self, abs: u64) -> Option<u64> {
        self.slot_at_abs(abs).map(|slot| slot.content_seq)
    }
}
