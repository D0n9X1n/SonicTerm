//! Joining a character to the cell before the cursor: always for a zero-width one, and for every
//! character of a grapheme cluster while a program counts clusters (mode 2027).

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::*;

/// U+FE0F, which asks for the emoji form of the character before it.
const EMOJI_SELECTOR: char = '\u{fe0f}';

impl Grid {
    /// Whether `character` can go on with the cluster before it. The ranges cover the text that never
    /// does, so it is still written in bulk.
    #[must_use]
    pub fn may_join_cluster(character: char) -> bool {
        !matches!(character,
            '\0'..='\u{7f}'
            | '\u{2500}'..='\u{259f}'
            | '\u{3000}'..='\u{3029}'
            | '\u{3041}'..='\u{3096}'
            | '\u{30a0}'..='\u{30ff}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{ff01}'..='\u{ff9d}')
    }

    /// Join `character` to the cluster before the cursor, and return false with nothing changed when
    /// it starts a cluster of its own. A cluster that becomes wide takes a second column, on the next
    /// row when its own has none left.
    pub fn join_cluster(
        &mut self,
        character: char,
        wrap_region: Option<(u16, u16)>,
        wrap_fill: Cell,
    ) -> bool {
        let Some(column) = self.previous_lead() else {
            // When: previous_lead finds no cell, the character starts the row.
            return false;
        };
        let row = usize::from(self.cursor.row);
        let lead = &self.visible[row].read()[column];
        let mut cluster = String::from(lead.ch);
        cluster.push_str(lead.extras().unwrap_or_default());
        cluster.push(character);
        if cluster.graphemes(true).nth(1).is_some() {
            // When: graphemes finds two, a boundary lies before `character`.
            return false;
        }
        // A mark keeps the width of its base. An emoji selector, a second half of a flag and an emoji
        // joined to a narrow base make a wide cluster.
        let widens = character == EMOJI_SELECTOR
            || character.width() == Some(2)
            || ('\u{1f1e6}'..='\u{1f1ff}').contains(&character);
        if !widens || lead.flags.contains(CellFlags::WIDE) || cluster.width() < 2 {
            // When: `widens` is false or the cluster is as wide as it gets, its cells stay in place.
            self.append_to_lead(column, character);
            return true;
        }
        let lead = lead.clone();
        self.visible[row].edit_cells()[column] = wrap_fill.clone();
        // The cluster can leave this row, so the row says itself that it changed.
        self.mark_row(self.cursor.row);
        self.content_changed_row(self.cursor.row);
        self.clear_pending_wrap();
        self.cursor.col = column as u16;
        let insert_mode = self.insert_mode;
        if insert_mode && column + 1 < usize::from(self.cols) {
            // insert_mode made room for one column already, so only the second one is new.
            self.insert_cells_with(self.cursor.row, self.cursor.col, 1, wrap_fill.clone());
            self.insert_mode = false;
        }
        self.put_char_of_width(
            lead.ch,
            2,
            lead.fg,
            lead.bg,
            lead.flags,
            lead.hyperlink(),
            lead.underline_style(),
            lead.underline_color(),
            wrap_region,
            wrap_fill,
        );
        self.insert_mode = insert_mode;
        if let Some(column) = self.previous_lead() {
            for part in cluster.chars().skip(1) {
                self.append_to_lead(column, part);
            }
        }
        true
    }

    /// The column of the character just before the cursor, or `None` when its row has none there.
    pub(super) fn previous_lead(&self) -> Option<usize> {
        let line = self.visible[usize::from(self.cursor.row)].read();
        let end = usize::from(self.cursor.col) + usize::from(self.wrote_last_column);
        let covered = |column: &usize| line[*column].flags.contains(CellFlags::WIDE_CONT);
        (0..end).rev().find(|column| !covered(column))
    }

    /// Add `character` to the cell at `column` on the cursor's row, unless the cell is full.
    pub(super) fn append_to_lead(&mut self, column: usize, character: char) {
        let row = usize::from(self.cursor.row);
        let length = self.visible[row].read()[column].extras_len();
        if length.saturating_add(character.len_utf8()) > MAX_CELL_EXTRAS_BYTES {
            // When: `length` leaves no room in MAX_CELL_EXTRAS_BYTES, drop `character`.
            return;
        }
        self.expand_text_row(self.cursor.row);
        let lead = &mut self.visible[row].edit_cells()[column];
        self.row_buffers.append_mark(lead, character);
        // A wide lead cell also covers the column after `column`.
        let lead_width = if lead.flags.contains(CellFlags::WIDE) { 2 } else { 1 };
        self.mark_row(self.cursor.row);
        self.content_changed_row(self.cursor.row);
        // A changed glyph in the last column revokes the wrap this row passes to the next.
        if column + lead_width >= usize::from(self.cols) {
            self.revoke_successor_wrap(self.cursor.row);
        }
        self.bump();
    }
}

#[cfg(test)]
#[path = "grid_graphemes_tests.rs"]
mod grid_graphemes_tests;
