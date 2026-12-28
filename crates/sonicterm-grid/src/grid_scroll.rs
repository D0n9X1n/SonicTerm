use std::iter::repeat_n;

use super::*;
use crate::line::{Ejected, LineStorage};

/// Rows of a region that move together in the time one fixed row takes to be put back.
const FIXED_ROW_MOVES: usize = 6;

impl RowSlot {
    /// Reuse a unique buffer, or replace a pinned row without copying any of its discarded cells.
    fn recycle(
        &mut self,
        cols: usize,
        fill: Cell,
        buffers: &mut RowBuffers,
        allocations: &mut u64,
    ) {
        if let Some(line) = self.unique() {
            // When: unique lends the line, no view reads it, so its own buffer becomes the blank.
            if line.len() == cols && line.blank_text(&fill) {
                // When: blank_text reset the codes, the row is ready for more text.
                return;
            }
            line.keep_boxes(buffers);
            if line.blank_in_place(cols, &fill) {
                // When: blank_in_place reset only the written columns, the rest already repeats fill.
                return;
            }
            if line.clear_for_reuse(cols) {
                *allocations = allocations.saturating_add(1);
            }
            line.resize(cols, fill);
        } else {
            // When: another owner still reads this line, the blank needs its own buffer.
            *self = Self::Owned(Line::flat_filled(cols, fill));
            *allocations = allocations.saturating_add(1);
        }
    }
}

impl Grid {
    /// Scroll the visible region up by `line_count` lines, pushing the topmost rows
    /// into scrollback.
    ///
    /// This is O(n) in `line_count` (the number of lines scrolled) rather than
    /// O(rows × cols): `pop_front` rotates the visible deque's ring head. With
    /// scrollback disabled or already at capacity, an unpinned row can be recycled
    /// as the new blank line. Pinned rows stay readable by their captured views.
    pub fn scroll_up(&mut self, line_count: u16) {
        self.scroll_up_with(line_count, Cell::default());
    }

    /// Scroll the visible region up by `line_count` lines, filling newly exposed rows
    /// with `fill`.
    pub fn scroll_up_with(&mut self, line_count: u16, fill: Cell) {
        self.clear_pending_wrap();
        let cols = self.cols as usize;
        let line_count = usize::from(line_count).min(self.visible.len());
        if line_count == 0 {
            // When: `line_count == 0`, the clamped scroll request has no effect.
            return;
        }
        let changed_at = self.next_content_seq();
        // repeat_n moves the original fill into the last row so one cell keeps its owned marks.
        for fill in repeat_n(fill, line_count) {
            let Some(mut row) = self.visible.pop_front() else {
                // When: the visible deque pop returns `None`, stop rather than inventing rows.
                break;
            };
            self.lines_scrolled = self.lines_scrolled.saturating_add(1);
            if self.scrollback_limit == 0 {
                // When: scrollback_limit is zero, recycle without copying the ejected contents. Every
                // position gets a new stamp below, so none moves with its row.
                row.recycle(cols, fill, &mut self.row_buffers, &mut self.row_storage_allocs);
                self.visible.push_back(row);
                continue;
            }
            let stamp = self.row_content_seq.pop_front();
            // An assignment through row_mut can replace the line's stamp. Do not detach a shared
            // row to store a stamp it already has, or just to compress it for history.
            if let Some(stamp) = stamp.filter(|stamp| *stamp > row.read().content_seq()) {
                row.scroll_edit(&mut self.row_storage_allocs).set_content_seq(stamp);
            }
            // Full history gives up its oldest row first, so the arriving one can reuse its buffers.
            let mut spare = None;
            if self.scrollback.len() >= self.scrollback_limit {
                let oldest = self.evict_oldest_row();
                // A row a view still reads keeps its buffers.
                let buffers = &mut self.row_buffers;
                spare = oldest
                    .and_then(|mut slot| slot.unique().map(|line| line.take_emptied(buffers)));
            }
            let buffers = &mut self.row_buffers;
            let packed =
                row.unique().and_then(|line| line.pack_text_for_history(&mut spare, buffers));
            let next = packed.and_then(|_| Line::next_text(cols, &fill, changed_at, buffers));
            if let Some(next) = next {
                // When: next is there, the row left as text and the one below starts as text at once.
                self.row_storage_allocs += u64::from(packed == Some(true));
                self.scrollback.push_back(row);
                self.visible.push_back(RowSlot::Owned(next));
                self.row_content_seq.push_back(changed_at);
                continue;
            }
            let ejected = match packed {
                Some(allocated) => {
                    Some(Ejected { cells: buffers.take_blank().unwrap_or_default(), allocated })
                }
                None => row.unique().and_then(|line| line.compact_for_history(&mut spare, buffers)),
            };
            let mut cells = match ejected {
                Some(ejected) => {
                    self.row_storage_allocs += u64::from(ejected.allocated);
                    ejected.cells
                }
                None => match spare {
                    // The arriving row stays as it is, so the evicted one's buffer becomes the blank.
                    Some(LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. }) => cells,
                    // The evicted row has no cells either, so a waiting row of blanks can be the new row.
                    _ => self.row_buffers.take_blank().unwrap_or_default(),
                },
            };
            // Trims and runs leave only copies of the ejected fill, so a matching scroll fill needs
            // copies only for the missing columns.
            debug_assert!(cells.windows(2).all(|pair| pair[0] == pair[1]));
            if !cells.first().is_some_and(|cell| crate::line::same_as_fill(cell, &fill)) {
                // the released copies differ from the scroll's fill, so they are cleared before refilling.
                cells.clear();
            }
            cells.truncate(cols);
            if cells.capacity() < cols {
                // the buffer was narrower than `cols`, growing it allocated.
                cells.reserve_exact(cols - cells.len());
                self.row_storage_allocs = self.row_storage_allocs.saturating_add(1);
            }
            crate::line::fill_to(&mut cells, cols, fill);
            let mut blank = RowSlot::Owned(Line::from_uniform(cells));
            self.scrollback.push_back(row);
            blank.edit().set_content_seq(changed_at);
            self.visible.push_back(blank);
            self.row_content_seq.push_back(changed_at);
        }
        if self.scrollback_limit == 0 {
            // Without history each scrolled row was recycled, so the semantic anchor and the prompt
            // regions move up with their rows and are evicted with them, as a history drain does.
            self.rebase_prompts_after_drain(line_count as u64);
            self.rebase_semantic(line_count as u64);
            // With no history, absolute rows are fixed screen positions. Every
            // one received different content after the rotation, not just the
            // newly blank row at the bottom.
            self.row_content_seq.make_contiguous().fill(changed_at);
        }
        self.check_history_budget(line_count);

        // Every row's content shifted up — the entire visible region
        // changed identity, so every cached span set is stale. The dirty
        // bitset is keyed on visible-row index (0..rows), not by row
        // identity, so a full mark_all is the simplest correct option
        // and costs nothing at terminal row counts (~40).
        self.mark_all();
        self.bump();
    }

    /// Enforce the retained budget on the scroll path, amortized, after `line_count` rows entered history.
    ///
    /// Alt-screen transitions and resizes enforce it too, but ordinary output reaches neither, and
    /// `cat` alone can fill history past the budget. The check walks every row: per scroll it would
    /// make a long `cat` quadratic in history depth. One walk per `ROWS_BETWEEN_BUDGET_CHECKS`
    /// scrolls bounds the overshoot to that many rows while keeping the scroll path linear. That
    /// many wide, rich rows can hold several budgets, so history past the whole budget by itself, a
    /// sum that is kept, is cut at once.
    pub(super) fn check_history_budget(&mut self, line_count: usize) {
        self.rows_since_budget_check = self.rows_since_budget_check.saturating_add(line_count);
        if self.rows_since_budget_check >= ROWS_BETWEEN_BUDGET_CHECKS
            || self.scrollback.totals().held() > GRID_BUDGET_BYTES
        {
            self.rows_since_budget_check = 0;
            self.trim_scrollback_to_reported_budget(GRID_BUDGET_BYTES);
        }
    }

    /// Scroll the visible region DOWN by `line_count` lines: every row
    /// moves down by `line_count`, the topmost `line_count` rows become
    /// blank, and the bottom `line_count` rows fall off the end of the
    /// visible region.
    ///
    /// Scrollback is NOT touched (this is the inverse of `scroll_up`
    /// and is only meaningful for alt-screen / DECSTBM use). Marks
    /// every visible row dirty since rows shifted identity.
    pub fn scroll_down(&mut self, line_count: u16) {
        self.scroll_down_with(line_count, Cell::default());
    }

    /// Scroll the visible region down by `line_count` lines, filling newly exposed rows
    /// with `fill`.
    pub fn scroll_down_with(&mut self, line_count: u16, fill: Cell) {
        self.clear_pending_wrap();
        let cols = self.cols as usize;
        let rows = self.rows as usize;
        if rows == 0 {
            // When: `rows == 0`, no visible screen region exists to shift down.
            return;
        }
        let line_count = (line_count as usize).min(rows);
        if line_count == 0 {
            // When: `line_count == 0`, preserve row identity and revision.
            return;
        }
        self.invalidate_input_on_row_move(0, rows - 1);
        for fill in repeat_n(fill, line_count) {
            // Drop bottom row, recycle it as the new blank top row.
            let Some(mut row) = self.visible.pop_back() else {
                // When: the visible deque pop returns `None`, stop rather than inventing rows.
                break;
            };
            row.recycle(cols, fill, &mut self.row_buffers, &mut self.row_storage_allocs);
            self.visible.push_front(row);
        }
        self.clear_soft_wraps_in_visible_range(0, rows);
        // Every row's identity shifted at fixed absolute screen positions.
        self.mark_all();
        self.content_changed_all();
        self.bump();
    }

    /// Scroll a sub-region `[top, bottom]` (inclusive, visible-row
    /// coordinates) UP by `line_count` lines. Rows above `top` and below
    /// `bottom` are left untouched; rows inside the region shift up
    /// by `line_count` and the bottom `line_count` rows of the region become blank.
    /// Proper sub-regions do not touch scrollback. A region covering the whole
    /// visible grid delegates to the full-screen scroll path, so ejected rows
    /// enter history when scrollback is enabled.
    ///
    /// Every row in `[top, bottom]` is marked dirty: even rows whose
    /// content is "the same string they had two scrolls ago" must be
    /// invalidated because the `LineQuadCache` is keyed on
    /// `(pane_id, abs_row, content-hash)` — if the dirty bit is not
    /// set for a moved-into row whose new content happens to collide
    /// with a previously-cached hash for the same `abs_row`, the
    /// renderer would replay stale quads. Marking the entire region
    /// dirty is the simple correct option and costs nothing at
    /// terminal row counts.
    pub fn scroll_region_up(&mut self, top: u16, bottom: u16, line_count: u16) {
        self.scroll_region_up_with(top, bottom, line_count, Cell::default());
    }

    /// Scroll a sub-region up, filling newly exposed rows with `fill`.
    pub fn scroll_region_up_with(&mut self, top: u16, bottom: u16, line_count: u16, fill: Cell) {
        self.clear_pending_wrap();
        let rows = self.rows as usize;
        if rows == 0 {
            // When: `rows == 0`, the requested scroll region is empty.
            return;
        }
        let top_i = top as usize;
        let bot_i = (bottom as usize).min(rows.saturating_sub(1));
        if top_i > bot_i {
            // When: `top_i > bot_i`, reject the invalid scroll region.
            return;
        }
        // When the scroll region covers the entire visible grid, the
        // semantic operation is identical to a full-screen scroll —
        // and that means ejected lines MUST be pushed into scrollback.
        // Without this routing, a DECSTBM that explicitly sets margins
        // equal to the full screen (e.g. `ESC[1;Nr`, or the historical
        // `ESC[r` lowering bug where omitted params were stored as
        // `Some(0)..Some(rows-1)`) silently drops every line that
        // scrolls off the top — breaking interactive TUIs like Claude
        // Code that briefly set full-screen margins and then redraw,
        // leaving stale text bleeding through behind their UI. Fixes
        // (and the real cause).
        if top_i == 0 && bot_i == rows.saturating_sub(1) {
            // When: `top_i == 0` and `bot_i` is the last row, route ejected rows to history.
            self.scroll_up_with(line_count, fill);
            return;
        }
        let region_len = bot_i - top_i + 1;
        let line_count = (line_count as usize).min(region_len);
        if line_count == 0 {
            // When: `line_count == 0`, preserve every row in the scroll region.
            return;
        }
        self.invalidate_input_on_row_move(top_i, bot_i);
        let blank_start = bot_i + 1 - line_count;
        self.move_region_up(top_i, bot_i, line_count);
        for (row, fill) in (blank_start..=bot_i).zip(repeat_n(fill, line_count)) {
            let (buffers, allocations) = (&mut self.row_buffers, &mut self.row_storage_allocs);
            self.visible[row].recycle(self.cols as usize, fill, buffers, allocations);
        }
        let bottom = bottom.min(self.rows.saturating_sub(1));
        self.clear_soft_wraps_in_visible_range(top_i, bot_i.saturating_add(2));
        self.mark_range(top, bottom);
        self.content_changed_range(top, bottom);
        self.bump();
    }

    /// Move the first `line_count` rows of the region `[top, bottom]` behind its other rows.
    fn move_region_up(&mut self, top: usize, bottom: usize, line_count: usize) {
        let below = self.visible.len() - 1 - bottom;
        if line_count > 1 || FIXED_ROW_MOVES * (top + below) >= bottom - top {
            // When: line_count is above one or many rows are fixed, moving the region is the shorter way.
            self.region_slots(top, bottom).rotate_left(line_count);
            return;
        }
        // Turning the ring moves every row at no cost, so only the fixed rows are put back: the ones
        // above the region step over its first row, and the ones below it do after the turn.
        for row in (0..top).rev() {
            self.visible.swap(row, row + 1);
        }
        self.visible.rotate_left(1);
        for row in (bottom + 1..=bottom + below).rev() {
            self.visible.swap(row, row - 1);
        }
    }

    /// The rows `[top, bottom]` as one slice, which moves in one step.
    fn region_slots(&mut self, top: usize, bottom: usize) -> &mut [RowSlot] {
        if !self.visible.as_slices().1.is_empty() {
            self.visible.make_contiguous();
        }
        &mut self.visible.as_mut_slices().0[top..=bottom]
    }

    /// Scroll a sub-region `[top, bottom]` (inclusive, visible-row
    /// coordinates) DOWN by `line_count` lines. Mirror of [`Self::scroll_region_up`];
    /// see that doc for the dirty-bit / cache-invalidation rationale.
    pub fn scroll_region_down(&mut self, top: u16, bottom: u16, line_count: u16) {
        self.scroll_region_down_with(top, bottom, line_count, Cell::default());
    }

    /// Scroll a sub-region down, filling newly exposed rows with `fill`.
    pub fn scroll_region_down_with(&mut self, top: u16, bottom: u16, line_count: u16, fill: Cell) {
        self.clear_pending_wrap();
        let rows = self.rows as usize;
        if rows == 0 {
            // When: `rows == 0`, the requested scroll region is empty.
            return;
        }
        let top_i = top as usize;
        let bot_i = (bottom as usize).min(rows.saturating_sub(1));
        if top_i > bot_i {
            // When: `top_i > bot_i`, reject the invalid scroll region.
            return;
        }
        let region_len = bot_i - top_i + 1;
        let line_count = (line_count as usize).min(region_len);
        if line_count == 0 {
            // When: `line_count == 0`, preserve every row in the scroll region.
            return;
        }
        self.invalidate_input_on_row_move(top_i, bot_i);
        self.region_slots(top_i, bot_i).rotate_right(line_count);
        for (slot, fill) in
            self.visible.range_mut(top_i..top_i + line_count).zip(repeat_n(fill, line_count))
        {
            slot.recycle(
                self.cols as usize,
                fill,
                &mut self.row_buffers,
                &mut self.row_storage_allocs,
            );
        }
        let bottom = bottom.min(self.rows.saturating_sub(1));
        self.clear_soft_wraps_in_visible_range(top_i, bot_i.saturating_add(2));
        self.mark_range(top, bottom);
        self.content_changed_range(top, bottom);
        self.bump();
    }
}

#[cfg(test)]
#[path = "grid_scroll_tests.rs"]
mod grid_scroll_tests;

#[cfg(test)]
#[path = "grid_scroll_eject_tests.rs"]
mod grid_scroll_eject_tests;
