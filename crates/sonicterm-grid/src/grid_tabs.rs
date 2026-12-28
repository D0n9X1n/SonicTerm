//! Tab stops, and the cursor moves that follow them.

use super::*;

/// The columns a tab stops at. Every eighth column is one until a program sets or clears a stop.
#[derive(Debug, Clone, Default)]
pub(super) struct TabStops {
    /// One bit for each column a grid can have, so a resize neither adds nor loses a stop.
    custom: Option<Box<[u64; Self::WORDS]>>,
}

impl TabStops {
    const WORDS: usize = MAX_GRID_AXIS as usize / 64;
    /// Bits 0, 8, 16 and so on of one word.
    const DEFAULT_WORD: u64 = 0x0101_0101_0101_0101;

    /// Heap bytes of the program's own stops.
    pub(super) fn heap_bytes(&self) -> usize {
        self.custom.as_ref().map_or(0, |words| size_of_val(&**words))
    }

    fn contains(&self, col: u16) -> bool {
        match &self.custom {
            None => col.is_multiple_of(8),
            Some(words) => {
                words.get(usize::from(col / 64)).is_some_and(|word| word & (1 << (col % 64)) != 0)
            }
        }
    }

    fn put(&mut self, col: u16, stop: bool) {
        let words = self.custom.get_or_insert_with(|| Box::new([Self::DEFAULT_WORD; Self::WORDS]));
        if let Some(word) = words.get_mut(usize::from(col / 64)) {
            let shift = col % 64;
            *word = (*word & !(1 << shift)) | (u64::from(stop) << shift);
        }
    }
}

impl Grid {
    /// Advance the cursor to the next tab stop, or to the last column when no stop follows.
    pub fn tab(&mut self) {
        self.tab_forward(1);
    }

    /// The column a tab leads to from `column`.
    pub(super) fn tab_target(&self, column: u16) -> u16 {
        let last_col = self.cols.saturating_sub(1);
        (column.saturating_add(1)..last_col)
            .find(|col| self.tab_stops.contains(*col))
            .unwrap_or(last_col)
    }

    /// Advance the cursor by `count` tab stops, ending at the last column when they run out.
    pub fn tab_forward(&mut self, count: u16) {
        let last_col = self.cols.saturating_sub(1);
        let target = (self.cursor.col.saturating_add(1)..last_col)
            .filter(|col| self.tab_stops.contains(*col))
            .nth(usize::from(count.max(1)) - 1)
            .unwrap_or(last_col);
        self.goto(self.cursor.row, target);
    }

    /// Move the cursor back by `count` tab stops, ending at the first column when they run out.
    pub fn tab_back(&mut self, count: u16) {
        let target = (0..self.physical_cursor_col())
            .rev()
            .filter(|col| self.tab_stops.contains(*col))
            .nth(usize::from(count.max(1)) - 1)
            .unwrap_or(0);
        self.goto(self.cursor.row, target);
    }

    /// Set or clear the tab stop in the cursor's column.
    pub fn set_tab_stop(&mut self, stop: bool) {
        self.tab_stops.put(self.physical_cursor_col(), stop);
    }

    /// Clear every tab stop, so a tab goes to the last column.
    pub fn clear_tab_stops(&mut self) {
        self.tab_stops.custom = Some(Box::new([0; TabStops::WORDS]));
    }

    /// Restore a stop in every eighth column.
    pub fn reset_tab_stops(&mut self) {
        self.tab_stops = TabStops::default();
    }
}
