//! Where a row's text ends, read from its storage and not from every blank column behind it, and
//! whether the last column of the row above is part of the line it continues.

use super::{Cell, CellFlags, Line, LineStorage};

/// Whether `cell` can be dropped from the end of a line: no character, no link, and no line drawn under,
/// over or through it. A background color alone does not keep it, or every painted row would wrap.
fn droppable(cell: &Cell) -> bool {
    let drawn = CellFlags::UNDERLINE
        | CellFlags::OVERLINE
        | CellFlags::STRIKETHROUGH
        | CellFlags::WIDE
        | CellFlags::WIDE_CONT;
    matches!(cell.ch, ' ' | '\0') && !cell.has_fat() && !cell.flags.intersects(drawn)
}

impl Line {
    /// Whether the row above ends in a blank column only because the wide character this row starts
    /// with did not fit there. That column is no part of the line.
    #[must_use]
    pub fn wrap_padded(&self) -> bool {
        self.row.wrap_padded()
    }

    /// Mark a soft-wrapped row as [`Self::wrap_padded`]; ending the wrap ends this too.
    pub(crate) fn set_wrap_padded(&mut self) {
        self.row.set_wrap_padded();
    }

    /// Columns of this row that belong to its line, when `below` is the row after it. All of them do, except
    /// for the last one if `below` is [`Self::wrap_padded`]: text that joins the two rows leaves it out.
    #[must_use]
    pub fn line_columns(&self, below: Option<&Line>) -> usize {
        self.len().saturating_sub(usize::from(below.is_some_and(Line::wrap_padded)))
    }

    /// The first column whose character is gone once this row is clipped to `cols` columns: a wide one goes
    /// when either of its halves does.
    #[must_use]
    pub fn cut_from(&self, cols: u16) -> u16 {
        let last = usize::from(cols.saturating_sub(1));
        let halved = usize::from(cols) < self.len()
            && self.get(last).is_some_and(|cell| cell.flags.contains(CellFlags::WIDE));
        cols - u16::from(halved)
    }

    /// Whether the last column holds nothing that a line would lose with it.
    pub(crate) fn ends_blank(&self) -> bool {
        self.len().checked_sub(1).and_then(|last| self.get(last)).is_none_or(droppable)
    }

    /// Columns from the row's start through its last cell that is not blank.
    #[must_use]
    pub fn text_columns(&self) -> usize {
        // Every form but Flat and Cluster stores its last cell once for all columns up to the width.
        let (stored, len) = match self.row.storage() {
            LineStorage::Flat(cells) => ((self.row.tail_start() + 1).min(cells.len()), cells.len()),
            LineStorage::Packed { row, len } => (row.codes.len().min(*len), *len),
            LineStorage::Colored(row) => (row.stored(), row.width()),
            LineStorage::Trimmed { cells, len } => (cells.len(), *len),
            LineStorage::Cluster(runs) => {
                // When: storage is Cluster, whole runs are dropped from the end.
                let mut len = self.len();
                for run in runs.iter().rev() {
                    if !droppable(&run.cell) {
                        // When: droppable is false, the text ends with this run.
                        break;
                    }
                    len -= run.count;
                }
                return len;
            }
        };
        match self.get_range(0, stored).rposition(|cell| !droppable(cell)) {
            // The last stored cell repeats to the width.
            Some(last) if last + 1 == stored => len,
            Some(last) => last + 1,
            None => 0,
        }
    }
}

#[cfg(test)]
#[path = "line_extent_tests.rs"]
mod line_extent_tests;
