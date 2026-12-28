//! Origin mode, the reports for the ANSI modes, and the soft reset.

use crate::vt::*;

impl Performer {
    /// The first and last row a program can address: the scroll region in origin mode, else the screen.
    fn addressable_rows(&self) -> (u16, u16) {
        if self.origin_mode {
            self.effective_scroll_region()
        } else {
            // When: origin_mode is reset, every row of the screen has its own address.
            (0, self.grid.rows.saturating_sub(1))
        }
    }

    /// Move to `row` counted from the first addressable row, stopping at the last one.
    pub(in crate::vt) fn goto_addressed(&mut self, row: u16, col: u16) {
        let (first, last) = self.addressable_rows();
        self.grid.goto(first.saturating_add(row).min(last), col);
    }

    /// Return to a saved screen `row`, kept among the addressable rows.
    pub(in crate::vt) fn goto_saved(&mut self, row: u16, col: u16) {
        let (first, last) = self.addressable_rows();
        self.grid.goto(row.max(first).min(last), col);
    }

    /// Set or reset origin mode (DECOM), which homes the cursor.
    pub(in crate::vt) fn set_origin_mode(&mut self, set: bool) {
        self.origin_mode = set;
        self.goto_addressed(0, 0);
    }

    /// Answer the cursor-position query with the one-based position CUP would return to.
    pub(in crate::vt) fn report_cursor_position(&self) {
        let (first, _) = self.addressable_rows();
        let row = self.grid.cursor.row.saturating_sub(first).saturating_add(1);
        let col = self.grid.physical_cursor_col().saturating_add(1);
        self.reply(format!("\x1b[{row};{col}R").as_bytes());
    }

    /// The DECRQM state of ANSI mode `mode`: 1 set, 2 reset, 0 for a mode this parser does not store.
    pub(in crate::vt) fn ansi_mode_state(&self, mode: u16) -> u8 {
        let set = match mode {
            4 => self.grid.insert_mode(),
            20 => self.newline_mode,
            _ => {
                // When: mode is not stored, 0 tells the program so at once.
                return 0;
            }
        };
        // A set mode reads 1 and a reset one 2.
        2 - u8::from(set)
    }

    /// Clear (TBC) the tab stop under the cursor for 0, or every stop for 3.
    pub(in crate::vt) fn clear_tab_stops(&mut self, selector: u16) {
        match selector {
            0 => self.grid.set_tab_stop(false),
            3 => self.grid.clear_tab_stops(),
            _ => {
                // When: selector names line stops or nothing known, the character stops stay.
            }
        }
    }

    /// Reset the modes a crashed program leaves behind (DECSTR) without touching the text, the
    /// cursor's place, the tab stops or the screen shown. As in xterm, autowrap returns to on.
    pub(in crate::vt) fn soft_reset(&mut self) {
        self.reset_attrs();
        self.current_hyperlink = None;
        self.charsets = Default::default();
        self.origin_mode = false;
        self.scroll_top = None;
        self.scroll_bottom = None;
        self.app_cursor_keys = false;
        self.app_keypad = false;
        self.grid.set_insert_mode(false);
        self.grid.set_autowrap(true);
        self.set_reverse_video(false);
        self.show_cursor();
        self.save_home_cursor();
    }
}

#[cfg(test)]
#[path = "vt_cursor_modes_tests.rs"]
mod vt_cursor_modes_tests;
