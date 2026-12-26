//! A row's storage, its stamp, and how much of its end is known to be blank.
//!
//! A flat row usually ends in copies of one cell. Leaving the screen, it is stored without them,
//! and finding where they start by reading every column costs more on a wide window than writing
//! a short line does. The row therefore remembers a column from which every cell is the same.
//!
//! The storage is private to this module, so nothing can change a cell and leave that column
//! wrong: a caller gets either named columns, which move the column past them, or the whole
//! storage, which forgets it.

use super::{same_as_fill, Cell, LineStorage};

const SOFT_WRAPPED_FROM_PREVIOUS: u64 = 1 << 63;
const TAIL_SHIFT: u32 = 55;
const TAIL_CODES: u64 = 0xff;
const TAIL_MASK: u64 = TAIL_CODES << TAIL_SHIFT;
/// The tail is remembered to this many columns, which lets eight bits cover the widest grid.
const TAIL_STEP_COLUMNS: usize = 16;
/// The largest content stamp a row can hold; a stamp saturates here instead of reaching the flags.
pub(crate) const MAX_LINE_CONTENT_SEQ: u64 = (1 << TAIL_SHIFT) - 1;

/// Storage plus one packed word, so neither the tail nor the wrap mark enlarges a stored row.
#[derive(Clone)]
pub(super) struct StampedStorage {
    storage: LineStorage,
    /// The content sequence, the tail code above it, then the automatic-wrap mark in the high bit.
    /// Code zero means the tail is unknown; code `n` means it starts at step `n - 1`.
    stamp: u64,
}

impl StampedStorage {
    pub(super) fn new(storage: LineStorage) -> Self {
        Self { storage, stamp: 0 }
    }

    /// A flat row whose cells are all equal.
    pub(super) fn uniform(cells: Vec<Cell>) -> Self {
        let mut row = Self::new(LineStorage::Flat(cells));
        row.set_tail(0);
        row
    }

    /// The same stamp and wrap mark over other storage, whose tail is not known.
    pub(super) fn with_storage(&self, storage: LineStorage) -> Self {
        Self { storage, stamp: self.stamp & !TAIL_MASK }
    }

    #[inline]
    pub(super) fn storage(&self) -> &LineStorage {
        &self.storage
    }

    /// Borrow everything for a change of any kind, and forget the tail.
    #[inline]
    pub(super) fn storage_mut(&mut self) -> &mut LineStorage {
        self.stamp &= !TAIL_MASK;
        &mut self.storage
    }

    /// Borrow columns `[start, end)` of the row, expanding it to flat first. Only these cells can
    /// change, so a known tail still holds from `end` on.
    #[inline]
    pub(super) fn cells_mut(&mut self, start: usize, end: usize) -> &mut [Cell] {
        if !matches!(self.storage, LineStorage::Flat(_)) {
            self.storage_mut().to_flat();
        }
        let code = (self.stamp & TAIL_MASK) >> TAIL_SHIFT;
        if code != 0 && end > (code as usize - 1) * TAIL_STEP_COLUMNS {
            self.stamp = self.stamp & !TAIL_MASK | Self::tail_code(end) << TAIL_SHIFT;
        }
        match &mut self.storage {
            LineStorage::Flat(cells) => &mut cells[start..end],
            _ => unreachable!("just expanded"),
        }
    }

    /// Record that every cell from `start` to the end of this flat row is the same.
    pub(super) fn set_tail(&mut self, start: usize) {
        self.stamp = self.stamp & !TAIL_MASK | Self::tail_code(start) << TAIL_SHIFT;
        debug_assert!(self.tail_holds(), "the cells from {start} on differ");
    }

    /// Round up, so the remembered column is never before the real one; zero when out of range.
    #[inline]
    fn tail_code(start: usize) -> u64 {
        let code = start.div_ceil(TAIL_STEP_COLUMNS) as u64 + 1;
        if code > TAIL_CODES {
            0
        } else {
            // When: `code` is at most `TAIL_CODES`, it fits its bits; a larger one reads as unknown.
            code
        }
    }

    /// A column from which every cell of this flat row is the same; its length when unknown.
    #[inline]
    pub(super) fn tail_start(&self) -> usize {
        debug_assert!(self.tail_holds(), "a cell changed behind the remembered tail");
        let len = self.storage.len();
        match (self.stamp & TAIL_MASK) >> TAIL_SHIFT {
            0 => len,
            code => ((code as usize - 1) * TAIL_STEP_COLUMNS).min(len),
        }
    }

    /// Read every cell the remembered tail covers. Only debug builds pay for this.
    fn tail_holds(&self) -> bool {
        let code = (self.stamp & TAIL_MASK) >> TAIL_SHIFT;
        let LineStorage::Flat(cells) = &self.storage else {
            // When: the row is not Flat, only an unknown tail is allowed.
            return code == 0;
        };
        let start = (code as usize).saturating_sub(1) * TAIL_STEP_COLUMNS;
        code == 0
            || cells.get(start..).is_none_or(|tail| tail.windows(2).all(|pair| pair[0] == pair[1]))
    }

    pub(super) fn content_seq(&self) -> u64 {
        self.stamp & MAX_LINE_CONTENT_SEQ
    }

    pub(super) fn set_content_seq(&mut self, seq: u64) {
        self.stamp = self.stamp & !MAX_LINE_CONTENT_SEQ | seq.min(MAX_LINE_CONTENT_SEQ);
    }

    pub(super) fn soft_wrapped(&self) -> bool {
        self.stamp & SOFT_WRAPPED_FROM_PREVIOUS != 0
    }

    pub(super) fn set_soft_wrapped(&mut self, wrapped: bool) {
        self.stamp = self.stamp & !SOFT_WRAPPED_FROM_PREVIOUS | u64::from(wrapped) << 63;
    }

    /// Forget the stamp, the wrap mark and the tail.
    pub(super) fn reset_stamp(&mut self) {
        self.stamp = 0;
    }
}

/// Whether all `cells` are the same, reading the ones before `tail` and one for the tail itself.
#[inline]
pub(super) fn uniform_before(cells: &[Cell], tail: usize) -> bool {
    let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
        // When: `cells` is empty, there is no cell to repeat.
        return false;
    };
    cells[..tail].iter().all(|cell| same_as_fill(cell, first)) && same_as_fill(last, first)
}

#[cfg(test)]
#[path = "line_tail_tests.rs"]
mod line_tail_tests;
