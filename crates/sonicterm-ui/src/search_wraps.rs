//! Which scanned rows continue the row above them, and the units a search reads as one text.

use std::ops::Range;

/// Rows a unit spans before the next boundary may cut its line.
const UNIT_ROWS: u64 = 64;

/// The continuation rows of one scan, so a later scan knows a retained row's line without its text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Wraps {
    /// Sorted absolute rows. Row 0 is never listed: nothing retained precedes it.
    rows: Vec<u32>,
    /// History rows evicted before this scan, so a row keeps its number across evictions.
    evicted: u64,
}

impl Wraps {
    pub(super) fn new(evicted: u64) -> Self {
        Self { rows: Vec::new(), evicted }
    }

    /// The rows at or above `limit` of a scan `removed` rows ago, renumbered for this one.
    pub(super) fn rebased(&self, removed: usize, limit: usize) -> Self {
        let kept = self.rows.iter().filter_map(|&row| (row as usize).checked_sub(removed));
        let rows = kept.filter(|&row| row != 0 && row < limit).map(|row| row as u32).collect();
        Self { rows, evicted: self.evicted.saturating_add(removed as u64) }
    }

    /// [`Self::rebased`] with the sorted `changed` rows read again through `continues`. Allocates
    /// only when some row is listed.
    pub(super) fn with_changes(
        &self,
        removed: usize,
        changed: impl Iterator<Item = usize>,
        continues: impl Fn(usize) -> bool,
    ) -> Self {
        let old = self.rebased(removed, usize::MAX);
        let mut kept = old.rows.iter().map(|&row| row as usize).peekable();
        let mut next = Self::new(old.evicted);
        for row in changed {
            while let Some(retained) = kept.next_if(|&listed| listed < row) {
                next.push(retained, true);
            }
            kept.next_if_eq(&row);
            next.push(row, continues(row));
        }
        kept.for_each(|retained| next.push(retained, true));
        next.trim();
        next
    }

    /// Append `row`, which must follow every listed one, when its line `continues` the row above.
    pub(super) fn push(&mut self, row: usize, continues: bool) {
        if continues && row != 0 {
            self.rows.push(row as u32);
        }
    }

    /// Return spare storage once most of it is unused.
    pub(super) fn trim(&mut self) {
        if self.rows.capacity() > self.rows.len().saturating_mul(2) {
            self.rows.shrink_to_fit();
        }
    }

    /// Whether `row` continues the row above it.
    pub(super) fn joined(&self, row: usize) -> bool {
        self.rows.binary_search(&(row as u32)).is_ok()
    }

    /// The rows of the wrapped line holding `row`, found by bisecting its run of consecutive rows.
    fn line(&self, row: usize) -> Range<usize> {
        let next = self.rows.partition_point(|&listed| listed as usize <= row);
        // Consecutive rows keep one difference to their index, and no difference ever shrinks.
        let run = |from: usize, to: usize, key: i64| {
            let (mut low, mut high) = (from, to);
            while low < high {
                let middle = low + (high - low) / 2;
                if i64::from(self.rows[middle]) - (middle as i64) < key {
                    low = middle + 1;
                } else {
                    // When: the row at `middle` reaches `key`, the first such row is not after it.
                    high = middle;
                }
            }
            low
        };
        let start = if next > 0 && self.rows[next - 1] as usize == row {
            let first = run(0, next, row as i64 - (next as i64 - 1));
            self.rows[first] as usize - 1
        } else {
            // When: `row` is not listed, it starts its own line.
            row
        };
        let last = run(next, self.rows.len(), row as i64 + 1 - next as i64 + 1);
        let end = if self.rows.get(next).is_some_and(|&listed| listed as usize == row + 1) {
            self.rows[last - 1] as usize + 1
        } else {
            // When: the row below `row` is not listed, the line ends here.
            row + 1
        };
        start..end
    }

    /// The rows searched as one text with `row`: its wrapped line, cut into bounded parts.
    ///
    /// Cuts fall on document rows that are multiples of [`UNIT_ROWS`] and at least that far into
    /// the line. New output or an eviction therefore moves only the cuts next to it.
    pub(super) fn unit(&self, row: usize) -> Range<usize> {
        if self.rows.is_empty() {
            // When: `rows` is empty, every row is a line of its own.
            return row..row + 1;
        }
        let line = self.line(row);
        let after_cut = |at: usize| ((self.evicted + at as u64) % UNIT_ROWS) as usize;
        let earliest = line.start + UNIT_ROWS as usize;
        let first_cut = earliest + (UNIT_ROWS as usize - after_cut(earliest)) % UNIT_ROWS as usize;
        if row < first_cut {
            // When: `row` precedes `first_cut`, its unit starts with the line.
            return line.start..first_cut.min(line.end);
        }
        let start = row - after_cut(row);
        start..(start + UNIT_ROWS as usize).min(line.end)
    }
}

#[cfg(test)]
#[path = "search_wraps_tests.rs"]
mod search_wraps_tests;
