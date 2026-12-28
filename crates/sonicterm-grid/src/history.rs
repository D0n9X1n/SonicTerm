//! A screen's history rows and the running totals of what they retain.
//!
//! Retention asks what the grid holds on the scroll path and after each block a trim drops, under the
//! parser lock, so [`History`] keeps those sums as it changes rather than walk its rows. Its rows are reachable only through methods
//! that keep the totals exact, so no caller can change a row's storage behind the totals' back.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::grid::{RowSlot, SharedLine, ViewRetention};
use crate::line::Line;

/// What one history row retains, including the allocation that holds a shared line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RowCost {
    /// Reserved storage bytes: [`Line::approx_capacity_byte_size`].
    pub(crate) capacity: usize,
    /// Rare-attribute box bytes: [`Line::fat_attribute_bytes`].
    pub(crate) fat: usize,
    /// Live storage bytes: [`Line::approx_byte_size`].
    pub(crate) live: usize,
    /// Shared line headers excluding the cell payload already charged above.
    pub(crate) shared: usize,
}

impl RowCost {
    /// The cost of `row` as it is stored now.
    pub(crate) fn of(slot: &RowSlot) -> Self {
        Self { shared: slot.shared_bytes(), ..Self::payload(slot.read()) }
    }

    fn payload(row: &Line) -> Self {
        Self {
            shared: 0,
            capacity: row.approx_capacity_byte_size(),
            fat: row.fat_attribute_bytes(),
            live: row.approx_byte_size(),
        }
    }

    /// Bytes this cost stands for in what a grid retains; `live` is part of `capacity`.
    pub(crate) fn held(self) -> usize {
        self.capacity + self.fat + self.shared
    }

    /// `self` plus `other`.
    pub(crate) fn add(self, other: Self) -> Self {
        Self {
            capacity: self.capacity + other.capacity,
            fat: self.fat + other.fat,
            live: self.live + other.live,
            shared: self.shared + other.shared,
        }
    }

    /// `self` minus `other`, which a row's own cost never exceeds.
    fn sub(self, other: Self) -> Self {
        Self {
            capacity: self.capacity - other.capacity,
            fat: self.fat - other.fat,
            live: self.live - other.live,
            shared: self.shared - other.shared,
        }
    }
}

/// History rows, oldest first, with their summed [`RowCost`].
#[derive(Debug, Default)]
pub(crate) struct History {
    /// The rows, oldest first.
    rows: VecDeque<RowSlot>,
    /// The sum of every row's [`RowCost`], kept exact by every method that changes a row.
    totals: RowCost,
    // A row cloned from another grid may arrive with a newer stamp than the local clock.
    // Removing a prefix can leave this high, which only disables an optional shortcut.
    stamp_ceiling: u64,
    // Rows appended since the last cold pass, which tell a flood from ordinary output.
    appended: usize,
    // Oldest row not yet considered. FIFO drains rebase it even at a constant history length.
    next_cold: usize,
    // Span of the considered rows a view was reading. They are tried again before any row is given
    // up, or how long history lasts would depend on when the view happened to be open.
    skipped: std::ops::Range<usize>,
}

impl History {
    /// An empty history with room for `row_count` rows, so filling it does not reserve twice.
    pub(crate) fn with_capacity(row_count: usize) -> Self {
        Self { rows: VecDeque::with_capacity(row_count), ..Self::default() }
    }

    /// The summed cost of every row, read in O(1).
    pub(crate) fn totals(&self) -> RowCost {
        self.totals
    }

    /// Upper bound on the retained content stamps; refreshed by full row passes.
    pub(crate) fn stamp_ceiling(&self) -> u64 {
        self.stamp_ceiling
    }

    /// Number of rows.
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are no rows.
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Row slots the deque has reserved.
    pub(crate) fn capacity(&self) -> usize {
        self.rows.capacity()
    }

    /// The row at `index`, oldest first.
    pub(crate) fn get(&self, index: usize) -> Option<&Line> {
        self.rows.get(index).map(RowSlot::read)
    }

    pub(crate) fn needs_promotion(&self, index: usize) -> bool {
        matches!(self.rows.get(index), Some(RowSlot::Owned(_)))
    }

    /// Compaction changes only reserved bytes; do not rescan rare attributes or other rows. For a
    /// display, a cold row whose turn has not come is packed first: a view keeps the form it reads,
    /// which must not depend on how far packing lags behind the output.
    pub(crate) fn compact_for_view(&mut self, index: usize, display: bool) {
        let cold = index < self.rows.len().saturating_sub(Self::HOT_ROWS);
        if display && cold && (index >= self.next_cold || self.skipped.contains(&index)) {
            self.pack_row(index);
        }
        let slot = &mut self.rows[index];
        let before = slot.read().approx_capacity_byte_size();
        slot.compact_for_view();
        self.totals.capacity -= before - slot.read().approx_capacity_byte_size();
    }

    /// Only the header changes on promotion. Updating its delta avoids scanning the row's cells.
    pub(crate) fn freeze(
        &mut self,
        index: usize,
        retention: &ViewRetention,
    ) -> Option<Arc<SharedLine>> {
        let slot = self.rows.get_mut(index)?;
        let before = slot.shared_bytes();
        let frozen = slot.freeze(retention);
        self.totals.shared += slot.shared_bytes() - before;
        Some(frozen)
    }

    /// Every row, oldest first.
    pub(crate) fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }

    /// Append `row` as the newest, adding its cost.
    pub(crate) fn push_back(&mut self, row: RowSlot) {
        self.totals = self.totals.add(RowCost::of(&row));
        self.stamp_ceiling = self.stamp_ceiling.max(row.read().content_seq());
        if self.rows.len() == self.rows.capacity() {
            // The ring counts against the budget. Doubling a long one would reserve megabytes of empty slots.
            let len = self.rows.len();
            self.rows.reserve_exact((len / 8).max(len.clamp(4, 256)));
        }
        self.rows.push_back(row);
        self.appended += 1;
    }

    /// Make the oldest row the newest one, with ASCII `text` in it. Returns false, with nothing changed, unless
    /// that row holds plain text in a buffer that fits, and no view reads it.
    pub(crate) fn turn_oldest_text(
        &mut self,
        text: &[u8],
        stamp: u64,
        wrapped: bool,
        columns: usize,
    ) -> bool {
        let Some(RowSlot::Owned(line)) = self.rows.front_mut() else {
            // When: front_mut finds no Owned row, a view can be reading it.
            return false;
        };
        let live = line.approx_byte_size();
        if !line.replace_history_text(text, columns) {
            // When: replace_history_text is false, the row leaves history as any other does.
            return false;
        }
        line.set_content_seq(stamp);
        line.set_soft_wrapped_from_previous(wrapped);
        self.totals.live = self.totals.live - live + line.approx_byte_size();
        if let Some(row) = self.rows.pop_front() {
            self.rows.push_back(row);
        }
        self.stamp_ceiling = self.stamp_ceiling.max(stamp);
        self.appended += 1;
        self.forget_oldest();
        true
    }

    /// Pack what one parser batch may. A flood evicts most rows before anything reads them, so it
    /// packs only a few; a quiet pass catches up afterwards.
    pub(crate) fn compact_cold_after_output(&mut self) {
        const FLOOD_ROWS: usize = 32;
        const FLOOD_PASS_ROWS: usize = 8;
        let limit = if self.appended > FLOOD_ROWS { FLOOD_PASS_ROWS } else { Self::PASS_ROWS };
        self.compact_cold_rows(limit);
    }

    /// Pack at most one block, and return whether cold rows are left to consider.
    pub(crate) fn compact_cold(&mut self) -> bool {
        self.compact_cold_rows(Self::PASS_ROWS);
        self.next_cold < self.rows.len().saturating_sub(Self::HOT_ROWS)
    }

    const HOT_ROWS: usize = 256;
    const PASS_ROWS: usize = 64;

    /// Do not revisit declined or pinned rows on every pass, or advance a stamp for a
    /// representation-only change.
    fn compact_cold_rows(&mut self, limit: usize) {
        self.appended = 0;
        let end = self.rows.len().saturating_sub(Self::HOT_ROWS).min(self.next_cold + limit);
        for index in self.next_cold..end {
            self.pack_or_skip(index);
        }
        self.next_cold = end.max(self.next_cold);
    }

    /// Pack the rows a view was reading when their turn came and has let go since. The caller is
    /// about to give rows up; an ordinary pass leaves these alone, so it stays short.
    pub(crate) fn pack_skipped(&mut self) {
        for index in std::mem::take(&mut self.skipped) {
            self.pack_or_skip(index);
        }
    }

    /// Pack the row at `index`, or widen `skipped` to it while a view reads it.
    fn pack_or_skip(&mut self, index: usize) {
        if !self.pack_row(index) {
            // An empty span starts at the first row skipped; its own start means nothing.
            let start = (!self.skipped.is_empty()).then_some(self.skipped.start);
            self.skipped =
                start.map_or(index, |start| start.min(index))..self.skipped.end.max(index + 1);
        }
    }

    /// Pack the row at `index` if that saves memory. Returns `false` when a view is reading it.
    fn pack_row(&mut self, index: usize) -> bool {
        let Some(line) = self.rows[index].unique() else {
            // When: unique fails, a view owns the exact backing; do not copy it for packing.
            return false;
        };
        if line.wants_cold_pass() {
            // A row packed as it left the screen has nothing left to price, unless it owns a palette.
            let before = RowCost::payload(line);
            if line.pack_cold() {
                self.totals = self.totals.sub(before).add(RowCost::payload(line));
            }
        }
        true
    }

    /// Remove and return the oldest row, as [`Self::drain_front`] would. A full history does this for
    /// each new row.
    pub(crate) fn pop_front(&mut self) -> Option<RowSlot> {
        let row = self.rows.pop_front()?;
        self.totals = self.totals.sub(RowCost::of(&row));
        self.forget_oldest();
        Some(row)
    }

    /// Every index is one lower, because the oldest row is no longer there.
    fn forget_oldest(&mut self) {
        self.next_cold = self.next_cold.saturating_sub(1);
        self.skipped = self.skipped.start.saturating_sub(1)..self.skipped.end.saturating_sub(1);
    }

    /// Remove and return the newest row, for a screen that takes it back.
    pub(crate) fn pop_back(&mut self) -> Option<RowSlot> {
        let row = self.rows.pop_back()?;
        self.totals = self.totals.sub(RowCost::of(&row));
        let len = self.rows.len();
        self.next_cold = self.next_cold.min(len);
        self.skipped = self.skipped.start.min(len)..self.skipped.end.min(len);
        Some(row)
    }

    /// Every row, oldest first, for a rewrap that builds a new history from them. Each row is let go as
    /// it is read, so the two together hold little more than one.
    pub(crate) fn into_slots(self) -> std::collections::vec_deque::IntoIter<RowSlot> {
        self.rows.into_iter()
    }

    /// Remove the oldest `count` rows, subtracting their cost first; the caller may reuse or drop
    /// them, and either way they no longer count.
    pub(crate) fn drain_front(
        &mut self,
        count: usize,
    ) -> std::collections::vec_deque::Drain<'_, RowSlot> {
        let removed =
            self.rows.range(..count).map(RowCost::of).fold(RowCost::default(), RowCost::add);
        self.totals = self.totals.sub(removed);
        self.next_cold = self.next_cold.saturating_sub(count);
        self.skipped =
            self.skipped.start.saturating_sub(count)..self.skipped.end.saturating_sub(count);
        self.rows.drain(..count)
    }

    /// Run `change` on every row in order, replacing each row's cost with its cost after the
    /// change, and return whether any call returned `true`.
    pub(crate) fn update_each(&mut self, mut change: impl FnMut(&mut RowSlot) -> bool) -> bool {
        let mut any = false;
        let mut totals = RowCost::default();
        let mut ceiling = 0;
        for row in &mut self.rows {
            any |= change(row);
            totals = totals.add(RowCost::of(row));
            ceiling = ceiling.max(row.read().content_seq());
        }
        self.totals = totals;
        self.stamp_ceiling = ceiling;
        any
    }

    /// Release reserved storage in every row, then recount.
    pub(crate) fn shrink_rows(&mut self) {
        self.update_each(|row| {
            row.shrink_capacity_to_fit();
            false
        });
    }

    /// Shrink the deque's own slot reservation when it is at least twice the rows held, or the
    /// history is empty; row costs are unchanged.
    pub(crate) fn compact_spine(&mut self) {
        let len = self.rows.len();
        if self.rows.capacity() > len && (len == 0 || self.rows.capacity() >= len.saturating_mul(2))
        {
            // The spine reserves at least twice the rows held, or holds none: release it.
            self.rows.shrink_to_fit();
        }
    }

    /// Whether the totals equal a fresh sum over every row, for the debug oracle and tests.
    pub(crate) fn totals_match_rows(&self) -> bool {
        self.rows.iter().map(RowCost::of).fold(RowCost::default(), RowCost::add) == self.totals
    }

    /// Every slot, oldest first, for tests that count what each one holds.
    #[cfg(test)]
    pub(crate) fn slots(&self) -> impl Iterator<Item = &RowSlot> {
        self.rows.iter()
    }

    /// A history over `rows`, with their cost summed, for tests that build history directly.
    #[cfg(test)]
    pub(crate) fn from_rows(rows: VecDeque<Line>) -> Self {
        let rows: VecDeque<_> = rows.into_iter().map(RowSlot::Owned).collect();
        let totals = rows.iter().map(RowCost::of).fold(RowCost::default(), RowCost::add);
        let stamp_ceiling = rows.iter().map(|row| row.read().content_seq()).max().unwrap_or(0);
        Self { rows, totals, stamp_ceiling, appended: 0, next_cold: 0, skipped: 0..0 }
    }
}

impl<'history> IntoIterator for &'history History {
    type Item = &'history Line;
    type IntoIter =
        std::iter::Map<std::collections::vec_deque::Iter<'history, RowSlot>, fn(&RowSlot) -> &Line>;

    /// Every row, oldest first.
    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter().map(RowSlot::read)
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod history_tests;
