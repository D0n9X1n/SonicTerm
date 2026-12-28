//! Control sequences that move the cursor, edit cells or repeat a character.
//!
//! None of them owes a reply, opens a capture or changes a mode, so a whole one is run straight from
//! ground, without the general parser.

use super::*;

/// The most characters of a repeat written as one run. It bounds the buffer, not the repeat.
const REPEAT_RUN: usize = 256;

impl Performer {
    /// Run `action` with its first two parameters, zero for one left out. Returns false for an action
    /// this is not about, with nothing changed.
    pub(super) fn edit_screen(&mut self, action: char, first: u16, second: u16) -> bool {
        match action {
            'A' => {
                let row = self.row_above(first.max(1));
                let col = self.grid.cursor.col;
                self.grid.goto(row, col);
            }
            'B' => {
                let row = self.row_below(first.max(1));
                let col = self.grid.cursor.col;
                self.grid.goto(row, col);
            }
            'C' => {
                let count = first.max(1);
                let row = self.grid.cursor.row;
                let last_col = self.grid.cols.saturating_sub(1);
                let col = self.grid.cursor.col.saturating_add(count).min(last_col);
                self.grid.goto(row, col);
            }
            'D' => {
                let count = first.max(1);
                let row = self.grid.cursor.row;
                let col = self.grid.physical_cursor_col().saturating_sub(count);
                self.grid.goto(row, col);
            }
            'E' => {
                let row = self.row_below(first.max(1));
                self.grid.goto(row, 0);
            }
            'F' => {
                let row = self.row_above(first.max(1));
                self.grid.goto(row, 0);
            }
            'H' | 'f' => {
                let row = first.saturating_sub(1);
                let col = second.saturating_sub(1);
                self.goto_addressed(row, col);
            }
            'J' => {
                let mode = first;
                let (cursor_row, cursor_col) = (self.grid.cursor.row, self.grid.cursor.col);
                let (rows, cols) = (self.grid.rows, self.grid.cols);
                let is_alt = self.grid.is_alt();
                // Called only inside the log macro, so a disabled log builds no text.
                let will_blank = || match mode {
                    0 => format!(
                        "rows ({cursor_row},{cursor_col})..({cursor_row},{}) + ({},0)..({},{})",
                        cols.saturating_sub(1),
                        cursor_row + 1,
                        rows.saturating_sub(1),
                        cols.saturating_sub(1)
                    ),
                    1 => format!("(0,0)..({cursor_row},{cursor_col}) inclusive"),
                    2 => "entire screen".to_string(),
                    3 if is_alt => "<alternate screen, no-op>".to_string(),
                    3 => "saved history only".to_string(),
                    _ => "<unknown mode, no-op>".to_string(),
                };
                tracing::debug!(
                    target: "sonicterm_vt::erase",
                    "CSI {mode}J: cursor=({cursor_row},{cursor_col}), grid_size=({rows},{cols}), will_blank={}",
                    will_blank()
                );
                match mode {
                    0 => self.grid.erase_below_with(self.erase_fill_cell()),
                    1 => self.grid.erase_above_with(self.erase_fill_cell()),
                    2 => self.grid.erase_screen_with(self.erase_fill_cell()),
                    3 => self.grid.clear_scrollback(),
                    _ => {
                        // When: mode is not a defined ED operation, preserve every cell instead of erasing an unintended region.
                    }
                }
                self.erase_images_in_display(mode, (cursor_row, cursor_col));
            }
            'K' => {
                let mode = first;
                let (cursor_row, cursor_col) = (self.grid.cursor.row, self.grid.cursor.col);
                let (rows, cols) = (self.grid.rows, self.grid.cols);
                // Called only inside the log macro, so a disabled log builds no text.
                let will_blank = || match mode {
                    0 => format!(
                        "cells ({cursor_row},{cursor_col})..({cursor_row},{})",
                        cols.saturating_sub(1)
                    ),
                    1 => format!("cells ({cursor_row},0)..({cursor_row},{cursor_col}) inclusive"),
                    2 => {
                        format!("cells ({cursor_row},0)..({cursor_row},{})", cols.saturating_sub(1))
                    }
                    _ => "<unknown mode, no-op>".to_string(),
                };
                tracing::debug!(
                    target: "sonicterm_vt::erase",
                    "CSI {mode}K: cursor=({cursor_row},{cursor_col}), grid_size=({rows},{cols}), will_blank={}",
                    will_blank()
                );
                match mode {
                    0 => self.grid.erase_line_to_end_with(self.erase_fill_cell()),
                    1 => self.grid.erase_line_to_start_with(self.erase_fill_cell()),
                    2 => self.grid.erase_line_with(self.erase_fill_cell()),
                    _ => {
                        // When: mode is not a defined EL operation, preserve the row instead of blanking cells the sender did not select.
                    }
                }
            }
            'L' => {
                // CSI Ps L — IL (Insert Line). Insert `count` blank lines at the
                // cursor row, pushing the rest of the scroll region down.
                // ECMA-48: no-op when cursor is outside the active region.
                // xterm behaviour: cursor moves to column 0.
                let count = first.max(1);
                let (top, bot) = self.effective_scroll_region();
                let cur = self.grid.cursor.row;
                if cur >= top && cur <= bot {
                    self.grid.scroll_region_down_with(cur, bot, count, self.erase_fill_cell());
                    self.grid.cursor.col = 0;
                }
            }
            'M' => {
                // CSI Ps M — DL (Delete Line). Delete `count` lines starting at
                // the cursor row, pulling the region below up. Cursor->col 0.
                let count = first.max(1);
                let (top, bot) = self.effective_scroll_region();
                let cur = self.grid.cursor.row;
                if cur >= top && cur <= bot {
                    self.grid.scroll_region_up_with(cur, bot, count, self.erase_fill_cell());
                    self.grid.cursor.col = 0;
                }
            }
            '@' => {
                // ICH — Insert `count` blank cells at the cursor on the current
                // row, shifting trailing cells right and dropping overflow.
                let count = first.max(1) as usize;
                let cur = self.grid.settle_cursor();
                self.grid.insert_cells_with(cur.row, cur.col, count, self.erase_fill_cell());
            }
            'P' => {
                // DCH — Delete `count` cells at the cursor, shifting trailing
                // cells left and filling the right edge with blanks.
                let count = first.max(1) as usize;
                let cur = self.grid.settle_cursor();
                self.grid.delete_cells_with(cur.row, cur.col, count, self.erase_fill_cell());
            }
            'X' => {
                // ECH — Erase `count` cells starting at the cursor's cell with the
                // current SGR blank cell. The cursor stays on that cell. neo-tree's
                // per-row tail-clear pattern depends on this.
                let count = first.max(1) as usize;
                let cur = self.grid.settle_cursor();
                self.grid.erase_cells_with(cur.row, cur.col, count, self.erase_fill_cell());
            }
            'G' | '`' => {
                // CHA (G) / HPA (`) — Cursor to column first (1-based) on the
                // current row.
                let col_1 = first.max(1);
                let row = self.grid.cursor.row;
                self.grid.goto(row, col_1.saturating_sub(1));
            }
            'd' => {
                // VPA — Cursor to row `first` (1-based), column unchanged.
                let row_1 = first.max(1);
                let col = self.grid.cursor.col;
                self.goto_addressed(row_1.saturating_sub(1), col);
            }
            'b' => {
                // REP — Repeat last printable character `first` times at cursor.
                self.repeat_last(usize::from(first.max(1)));
            }
            _ => {
                // When: action is none of these, the general dispatcher knows it.
                return false;
            }
        }
        true
    }

    /// Print the last printed character `count` more times.
    fn repeat_last(&mut self, count: usize) {
        let Some(character) = self.last_printed_char else {
            // When: last_printed_char is gone, nothing was printed since another function ran.
            return;
        };
        if !(' '..='~').contains(&character) {
            // When: character is not printable ASCII, it can be wide or combine with the one before.
            for _ in 0..count {
                self.print_graphic(character);
            }
            return;
        }
        let run = [character as u8; REPEAT_RUN];
        let mut left = count;
        while left > 0 {
            let length = left.min(REPEAT_RUN);
            self.print_ascii_run(&run[..length]);
            left -= length;
        }
    }
}

#[cfg(test)]
#[path = "vt_edits_tests.rs"]
mod vt_edits_tests;
