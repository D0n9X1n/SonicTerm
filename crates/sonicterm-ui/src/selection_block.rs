//! Block (rectangular) selection: the same columns of every selected row.
//!
//! Copying puts a line break between rows, wrapped ones too, trims each row's trailing blanks and
//! takes a wide character whole when an edge falls on either of its halves.

use std::ops::Range;

use sonicterm_grid::grid::{CellFlags, Grid, Row};

use super::{Selection, SelectionExtent, SELECTION_EXTENT_MAX_CELLS, SELECTION_EXTENT_MAX_ROWS};

impl Selection {
    /// The block with one corner at `anchor` and the opposite one at `cursor`, both absolute rows
    /// and columns; the pair may be in any order.
    #[must_use]
    pub fn block(anchor: (u64, u16), cursor: (u64, u16)) -> Self {
        Self { end: cursor, block: true, ..Self::new(anchor.0, anchor.1) }
    }

    /// The block's text: each row's columns, trailing blanks trimmed, joined by line breaks.
    pub(super) fn block_text(&self, grid: &Grid) -> String {
        let (start, end) = self.normalized();
        let mut out = String::new();
        walk_block(grid, (start.0, end.0), (start.1, end.1), |index, text| {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(text);
        });
        out
    }
}

/// The columns a block from `first` to `last` (inclusive) covers in `row`, widened so a wide
/// character on either edge is whole, and cut at the row's end.
#[must_use]
pub fn block_columns(row: &Row, first: u16, last: u16) -> Range<usize> {
    let trails = |column: usize| {
        row.get(column).is_some_and(|cell| cell.flags.contains(CellFlags::WIDE_CONT))
    };
    let start = usize::from(first).min(row.len());
    let end = usize::from(last).saturating_add(1).min(row.len());
    if start >= end {
        // When: `start` is at or past `end`, the row is shorter than the block and gives nothing.
        return start..start;
    }
    start - usize::from(start > 0 && trails(start))..end + usize::from(trails(end))
}

/// The size of what copying the block between two (column, row) corners puts on the clipboard, and
/// the cells read for it. `start` is the top-left corner. The bounds are [`selection_extent`]'s: a
/// larger block is `capped` before any row is read.
///
/// [`selection_extent`]: super::selection_extent
pub fn block_extent_counted(
    grid: &Grid,
    start: (usize, u64),
    end: (usize, u64),
) -> (SelectionExtent, u64) {
    let rows = end.1.saturating_sub(start.1) + 1;
    // A wide character on each edge can add one column.
    let width = end.0.saturating_sub(start.0) as u64 + 3;
    if rows > SELECTION_EXTENT_MAX_ROWS
        || rows.saturating_mul(width) > SELECTION_EXTENT_MAX_CELLS as u64
    {
        // When: `rows` or the block's cells pass the bound, only the row span is claimed.
        return (SelectionExtent { rows, lines: 0, chars: 0, capped: true }, 0);
    }
    let mut extent = SelectionExtent { rows, ..SelectionExtent::default() };
    let columns = (start.0 as u16, end.0 as u16);
    let cells_read = walk_block(grid, (start.1, end.1), columns, |index, text| {
        extent.lines += 1;
        extent.chars += u64::from(index > 0) + text.chars().count() as u64;
    });
    (extent, cells_read)
}

/// Pass each retained row of `rows`, with its index from the first one and its trimmed text between
/// `columns`, to `emit`; returns the cells read. Both ranges are inclusive.
fn walk_block(
    grid: &Grid,
    rows: (u64, u64),
    columns: (u16, u16),
    mut emit: impl FnMut(u64, &str),
) -> u64 {
    let mut line = String::new();
    let mut cells_read = 0;
    for absolute in rows.0..=rows.1 {
        let Some(row) = grid.row_at_abs(absolute) else {
            // When: `row_at_abs` runs past the last buffered row, no later row exists either.
            break;
        };
        line.clear();
        let covered = block_columns(row, columns.0, columns.1);
        cells_read += covered.len() as u64;
        for cell in row.get_range(covered.start, covered.end) {
            if cell.flags.contains(CellFlags::WIDE_CONT) {
                // When: `cell` is a wide character's right half, its lead already gave the text.
                continue;
            }
            line.push(cell.ch);
            line.push_str(cell.extras().unwrap_or_default());
        }
        emit(absolute - rows.0, line.trim_end());
    }
    cells_read
}

#[cfg(test)]
#[path = "selection_block_tests.rs"]
mod selection_block_tests;
