//! When to hand text to the grid unwritten, because it scrolls away before anything can read it.

use super::vt_stream::valid_text;
use super::*;
use sonicterm_grid::grid::{flowing_text_len, length_before_string, start_of_last_lines};

/// What is known about the text ahead, as offsets in one piece of input.
#[derive(Default)]
pub(super) struct TextAhead {
    /// Up to here there is only text, tabs and line ends.
    end: usize,
    /// The start of the lines that fill the screen last. All text before it scrolls away.
    last_screen: usize,
    /// Lines in a row that had to be written after all.
    refused: usize,
}

/// With this many lines in a row that have to be written, looking ahead in the rest is not worth it.
const MAX_REFUSED_LINES: usize = 2;

/// Behind a line that has to be written, this much text is written before the next look ahead.
const UNSTORED_BYTES: usize = 4096;

impl Performer {
    /// With `offset` just behind a line feed in `bytes`, take the lines from there on that scroll off the
    /// screen within `bytes`, and return their length. `ahead` belongs to `bytes` and the scroll region.
    pub(super) fn take_unseen_lines(
        &mut self,
        bytes: &[u8],
        offset: usize,
        ahead: &mut TextAhead,
    ) -> usize {
        let (top, bottom) = self.effective_scroll_region();
        let height = usize::from(bottom.saturating_sub(top)) + 1;
        if self.grid.cursor.row != bottom || bytes.len() - offset < 2 * height {
            // When: the cursor.row is not the bottom one, or too few bytes are left, no whole screen scrolls away.
            return 0;
        }
        if self.tap.is_some() || self.charsets.graphics_active() || self.newline_mode {
            // When: a tap, a character set or newline_mode changes what a character does, all of it is written.
            return 0;
        }
        let kept = self.grid.region_feeds_history(top, bottom);
        if kept && (self.grid.cursor.col != 0 || !self.prints_plain_text()) {
            // When: the lines are `kept`, only plain ones from the first column on are stored at once.
            return 0;
        }
        // With mode 2027 on, only the writer knows which characters share a cell.
        let valid = [valid_text, |_: &[u8]| ""][usize::from(self.grapheme_clusters)];
        // Each byte is looked at once, however often the text is interrupted.
        let fresh = offset >= ahead.end;
        if fresh && kept && !self.grid.stores_first_line(&bytes[offset..], valid) {
            // When: the lines are `kept` and stores_first_line is false, those behind it are likely the same.
            let end = bytes.len().min(offset + UNSTORED_BYTES);
            *ahead = TextAhead { end, last_screen: offset, refused: 0 };
            return 0;
        }
        if fresh {
            let length = flowing_text_len(&bytes[offset..]);
            *ahead = TextAhead { end: offset + length, last_screen: offset, refused: 0 };
        }
        let text = &bytes[offset..ahead.end];
        if !kept {
            // When: the lines are not `kept`, one look skips all there is to skip.
            let looks = fresh.then(|| self.grid.skip_unseen_text(top, bottom, text, valid));
            return looks.unwrap_or(0);
        }
        if fresh {
            let lines = &text[..length_before_string(text)];
            ahead.last_screen = offset + start_of_last_lines(lines, height).unwrap_or(0);
        }
        if offset >= ahead.last_screen {
            // When: last_screen is reached, the lines from here on stay on the screen.
            return 0;
        }
        let text = &bytes[offset..ahead.last_screen];
        let taken = self.grid.store_unseen_lines(text, valid);
        if taken < text.len() {
            // The next line is one the writer has to print.
            ahead.refused = (ahead.refused + 1) * usize::from(taken == 0);
            if ahead.refused > MAX_REFUSED_LINES {
                ahead.last_screen = offset;
            }
        }
        taken
    }

    /// Whether a printed character gets a cell of the default style.
    fn prints_plain_text(&self) -> bool {
        self.fg == Color::Default
            && self.bg == Color::Default
            && self.graphic_flags().is_empty()
            && self.current_hyperlink.is_none()
            && self.underline_style == UnderlineStyle::Single
            && self.underline_color.is_none()
    }
}

#[cfg(test)]
#[path = "vt_flood_tests.rs"]
mod vt_flood_tests;
