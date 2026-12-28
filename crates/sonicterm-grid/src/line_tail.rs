//! A row's storage, its stamp, and how much of its end is known to be blank.
//!
//! A flat row usually ends in copies of one cell. Leaving the screen, it is stored without them,
//! and finding where they start by reading every column costs more on a wide window than writing
//! a short line does. The row therefore remembers a column from which every cell is the same.
//!
//! The storage is private to this module, so nothing can change a cell and leave that column
//! wrong: a caller gets either named columns, which move the column past them, or the whole
//! storage, which forgets it.

use super::{line_packed::plain_ascii, same_as_fill, Cell, LineStorage, RowBuffers};

const SOFT_WRAPPED_FROM_PREVIOUS: u64 = 1 << 63;
const TAIL_SHIFT: u32 = 55;
const TAIL_CODES: u64 = 0xff;
const TAIL_MASK: u64 = TAIL_CODES << TAIL_SHIFT;
/// The tail and the plain start are remembered to this many columns, which lets eight bits cover
/// the widest grid.
const TAIL_STEP_COLUMNS: usize = 16;
/// How many steps of columns at the start of the row are plain ASCII in the default colors with no
/// attributes. Zero knows nothing.
const PLAIN_SHIFT: u32 = 47;
const PLAIN_MASK: u64 = TAIL_CODES << PLAIN_SHIFT;
/// No cell owns rare attributes, so the cells can be priced, copied and freed without reading them.
const UNBOXED: u64 = 1 << 46;
/// Everything known about the cells, which any change not described to this module forgets.
const FACTS_MASK: u64 = TAIL_MASK | PLAIN_MASK | UNBOXED;
/// The row above ends in a blank column that is no part of the line both belong to, because the wide
/// character this row starts with did not fit there. Set only with the wrap mark.
const WRAP_PADDED: u64 = 1 << 45;
/// The largest content stamp a row can hold; a stamp saturates here instead of reaching the flags.
pub(crate) const MAX_LINE_CONTENT_SEQ: u64 = WRAP_PADDED - 1;

/// What a row knew about its cells before a writer borrowed some of them.
#[derive(Clone, Copy)]
pub(crate) struct Facts(u64);

impl Facts {
    /// The same facts, less UNBOXED when the run gave a cell rare attributes.
    #[inline]
    pub(crate) fn boxed_if(self, boxed: bool) -> Self {
        Self(self.0 & !(UNBOXED * u64::from(boxed)))
    }
}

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
        row.set_uniform();
        row
    }

    /// Record that every cell of this flat row equals its first.
    pub(super) fn set_uniform(&mut self) {
        self.stamp &= !FACTS_MASK;
        self.set_tail(0);
        if let LineStorage::Flat(cells) = &self.storage {
            // When: the storage is Flat, its first cell speaks for all of them.
            let Some(cell) = cells.first() else {
                // When: `cells` is empty, there is no cell to describe.
                return;
            };
            if !cell.has_fat() {
                self.stamp |= UNBOXED;
                if plain_ascii(cell) {
                    let steps = cells.len().div_ceil(TAIL_STEP_COLUMNS) as u64;
                    self.stamp |= steps.min(TAIL_CODES) << PLAIN_SHIFT;
                }
            }
        }
    }

    /// Whether every cell is plain ASCII in the default colors.
    #[inline]
    pub(super) fn plain(&self) -> bool {
        self.plain_until() >= self.storage.len()
    }

    /// A column before which every cell is plain ASCII in the default colors.
    #[inline]
    pub(super) fn plain_until(&self) -> usize {
        ((self.stamp & PLAIN_MASK) >> PLAIN_SHIFT) as usize * TAIL_STEP_COLUMNS
    }

    /// Whether no cell owns rare attributes.
    #[inline]
    pub(super) fn unboxed(&self) -> bool {
        self.stamp & UNBOXED != 0
    }

    /// Record that no cell owns rare attributes, after a caller took every box.
    pub(super) fn set_unboxed(&mut self) {
        self.stamp |= UNBOXED;
        debug_assert!(self.facts_hold());
    }

    /// Replace the storage with another form of the same cells, none of which owns rare attributes.
    pub(super) fn set_unboxed_storage(&mut self, storage: LineStorage) {
        *self.storage_mut() = storage;
        self.stamp |= UNBOXED;
        debug_assert!(self.facts_hold());
    }

    /// The same stamp and wrap mark over other storage, whose tail is not known.
    pub(super) fn with_storage(&self, storage: LineStorage) -> Self {
        Self { storage, stamp: self.stamp & !FACTS_MASK }
    }

    #[inline]
    pub(super) fn storage(&self) -> &LineStorage {
        &self.storage
    }

    /// Borrow everything for a change of any kind, and forget the tail.
    #[inline]
    pub(super) fn storage_mut(&mut self) -> &mut LineStorage {
        self.stamp &= !FACTS_MASK;
        &mut self.storage
    }

    /// Store `cells`, blank from `tail` on. `plain` says that all are plain ASCII in the default
    /// colors, and `unboxed` that none owns rare attributes.
    pub(super) fn set_text_cells(
        &mut self,
        cells: Vec<Cell>,
        tail: usize,
        plain: bool,
        unboxed: bool,
    ) {
        let plain_columns = usize::from(plain) * cells.len();
        let steps = plain_columns.div_ceil(TAIL_STEP_COLUMNS) as u64;
        *self.storage_mut() = LineStorage::Flat(cells);
        self.stamp |= (steps.min(TAIL_CODES) << PLAIN_SHIFT) | (UNBOXED * u64::from(unboxed));
        self.set_tail(tail);
        debug_assert!(self.facts_hold());
    }

    /// Borrow columns `[start, end)` of the row, expanding it to flat first. Only these cells can
    /// change, so a known tail still holds from `end` on.
    #[inline]
    pub(super) fn cells_mut(&mut self, start: usize, end: usize) -> &mut [Cell] {
        if !matches!(self.storage, LineStorage::Flat(_)) {
            self.storage_mut().to_flat();
        }
        self.stamp &= !(PLAIN_MASK | UNBOXED);
        let code = (self.stamp & TAIL_MASK) >> TAIL_SHIFT;
        if code != 0 && end > (code as usize - 1) * TAIL_STEP_COLUMNS {
            self.stamp = self.stamp & !TAIL_MASK | Self::tail_code(end) << TAIL_SHIFT;
        }
        match &mut self.storage {
            LineStorage::Flat(cells) => &mut cells[start..end],
            _ => unreachable!("just expanded"),
        }
    }

    /// Borrow columns `[start, end)` of a flat row for a writer that stores no rare attributes and
    /// reports what it wrote through [`Self::restore_facts`]. Until then nothing is known.
    #[inline]
    pub(super) fn run_cells_mut(&mut self, start: usize, end: usize) -> (&mut [Cell], Facts) {
        let facts = Facts(self.stamp & FACTS_MASK);
        self.stamp &= !FACTS_MASK;
        match &mut self.storage {
            LineStorage::Flat(cells) => (&mut cells[start..end], facts),
            _ => unreachable!("a run writer checks that the row is flat"),
        }
    }

    /// Keep what still holds of `facts` after a run over columns `[start, end)`; `plain` says
    /// whether the run itself was plain ASCII in the default colors.
    #[inline]
    pub(super) fn restore_facts(&mut self, facts: Facts, start: usize, end: usize, plain: bool) {
        let mut stamp = facts.0;
        if !plain {
            let steps =
                ((stamp & PLAIN_MASK) >> PLAIN_SHIFT).min((start / TAIL_STEP_COLUMNS) as u64);
            stamp = stamp & !PLAIN_MASK | steps << PLAIN_SHIFT;
        }
        let code = (stamp & TAIL_MASK) >> TAIL_SHIFT;
        if code != 0 && end > (code as usize - 1) * TAIL_STEP_COLUMNS {
            stamp = stamp & !TAIL_MASK | Self::tail_code(end) << TAIL_SHIFT;
        }
        self.stamp |= stamp;
        debug_assert!(self.facts_hold(), "a run ending at {end} broke what the row knew");
    }

    /// Store `cell` at `column` of the row, expanding it to flat first.
    #[inline]
    pub(super) fn put(&mut self, column: usize, cell: Cell) {
        let facts = Facts(self.stamp & FACTS_MASK).boxed_if(cell.has_fat());
        let plain = plain_ascii(&cell);
        let flat = matches!(self.storage, LineStorage::Flat(_));
        self.cells_mut(column, column + 1)[0] = cell;
        if flat {
            self.stamp &= !FACTS_MASK;
            self.restore_facts(facts, column, column + 1, plain);
        }
    }

    /// Take the storage out with its cells dropped, leaving an empty row. Its buffers stay, and
    /// `buffers` keeps the boxes the cells owned.
    pub(super) fn take_emptied(&mut self, buffers: &mut RowBuffers) -> LineStorage {
        let unboxed = self.unboxed();
        let mut storage = std::mem::replace(self.storage_mut(), LineStorage::Flat(Vec::new()));
        match &mut storage {
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => {
                // When: the storage is Flat or Trimmed, its cell buffer can become another row's.
                if unboxed {
                    // When: `unboxed` is known, forgetting the cells leaks nothing.
                    // SAFETY: zero is within capacity, and UNBOXED cells own no box that would leak.
                    unsafe { cells.set_len(0) };
                } else {
                    // When: `unboxed` is not known, the boxes that the cells own are kept.
                    buffers.empty(cells);
                }
            }
            LineStorage::Packed { row, .. } => row.empty_palette(buffers),
            LineStorage::Cluster(_) | LineStorage::Colored(_) => {
                // When: the storage is Cluster or Colored, its few cells or codes go with it.
            }
        }
        storage
    }

    /// Read every cell the remembered facts cover. Only debug builds and tests pay for this.
    pub(super) fn facts_hold(&self) -> bool {
        let cells = match &self.storage {
            LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } => cells.as_slice(),
            LineStorage::Cluster(_) | LineStorage::Packed { .. } | LineStorage::Colored(_) => &[],
        };
        self.tail_holds()
            && (!self.unboxed() || self.storage.fat_attribute_bytes() == 0)
            && cells.iter().take(self.plain_until()).all(plain_ascii)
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
        self.stamp =
            self.stamp & !(SOFT_WRAPPED_FROM_PREVIOUS | WRAP_PADDED) | u64::from(wrapped) << 63;
    }

    pub(super) fn wrap_padded(&self) -> bool {
        self.stamp & WRAP_PADDED != 0
    }

    pub(super) fn set_wrap_padded(&mut self) {
        debug_assert!(self.soft_wrapped());
        self.stamp |= WRAP_PADDED;
    }

    /// Forget the stamp, the wrap mark and all but that no cell owns rare attributes.
    pub(super) fn reset_stamp_keeping_unboxed(&mut self) {
        self.stamp &= UNBOXED;
    }

    /// Forget the stamp, the wrap mark and everything known about the cells.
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

// Lifecycle: UNBOXED cells own nothing, so StampedStorage frees their buffer without visiting each.
impl Drop for StampedStorage {
    fn drop(&mut self) {
        if !self.unboxed() {
            // When: unboxed is unknown, the vector drops every cell itself.
            return;
        }
        if let LineStorage::Flat(cells) | LineStorage::Trimmed { cells, .. } = &mut self.storage {
            // When: the storage is Flat or Trimmed, it holds one cell per column to skip.
            // SAFETY: zero is within capacity, and UNBOXED cells own no box that would leak.
            unsafe { cells.set_len(0) };
        }
    }
}

#[cfg(test)]
#[path = "line_tail_tests.rs"]
mod line_tail_tests;
