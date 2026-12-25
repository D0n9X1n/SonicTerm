//! Vim-style keyboard copy-mode state.
//!
//! Coordinates are `(col, row)` pairs in visible-grid cell space. The live
//! terminal cursor keeps moving independently; copy mode owns this separate
//! cursor plus an optional selection anchor.
//!
//! The application stores two shapes of this state, and neither produces a
//! selected range. Entering copy mode builds a read-only state via
//! [`CopyModeState::read_only_at`]: the cursor roams for reading,
//! [`CopyModeState::start_select`] is inert, and
//! [`CopyModeState::selected_range`] is `None`. Quick select builds a state
//! that is not read-only but carries a [`QuickSelectState`] and never sets an
//! anchor, so it has no range either; what a hint keypress copies is the
//! owned text captured by [`QuickSelectState::from_viewport`], which is a
//! snapshot and does not follow later writes to the grid it was scanned from.

use sonicterm_cfg::url_scan::find_urls;
use sonicterm_grid::grid::{Cell, CellFlags, Grid, Row};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMode {
    Cursor,
    Select,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickSelectState {
    pub hints: Vec<QuickSelectHint>,
    /// The grid's `scrollback_evicted` when the hints were scanned. Hint rows are
    /// scrollback-relative, so each history row evicted since then moves a hint up one row.
    pub scrollback_evicted: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickSelectHint {
    pub hint: char,
    pub row: usize,
    pub col_start: usize,
    /// The URL's last grid column on `row`; a wrapped URL goes on in the rows below.
    pub col_end: usize,
    pub text: String,
}

impl QuickSelectState {
    /// Scan the displayed viewport for URLs and label each with a keyboard hint.
    ///
    /// `view_top` is the scrollback-absolute row the pane displays at its top:
    /// `grid.scrollback_len()` on the live view, a history row when scrolled
    /// back. Only the `grid.rows` rows from there are read, so hints label
    /// exactly what is on screen. Rows the terminal wrapped are scanned as one
    /// line, so a wrapped URL gets one hint, at its first cell, that copies all
    /// of it; a URL that may continue below the last displayed row gets none.
    /// Hint rows stay scrollback-absolute and hint columns are grid columns.
    /// Hints are assigned in row-major order and run out after 26 matches. Each
    /// hint owns a copy of its URL text, so later writes to `grid` do not change
    /// what a hint keypress copies.
    pub fn from_viewport(grid: &Grid, view_top: usize) -> Self {
        Self::scan_viewport(grid, view_top).0
    }

    /// [`Self::from_viewport`], also returning how many rows the scan read. The scan stops at the
    /// line holding the 27th URL, so the count can be smaller than `grid.rows`.
    pub fn scan_viewport(grid: &Grid, view_top: usize) -> (Self, u64) {
        let mut hints = Vec::new();
        let mut rows_visited = 0u64;
        let scrollback_evicted = grid.scrollback_evicted();
        // Both buffers are reused for each logical line, so scanning allocates no string per row.
        let mut line = LogicalLine::default();
        let view_end = view_top + grid.rows as usize;
        for row_idx in view_top..view_end {
            let row = visible_row(grid, row_idx);
            if !row.is_some_and(Row::soft_wrapped_from_previous) {
                // When: soft_wrapped_from_previous is false or the row is missing, the gathered line ends.
                if !line.label_urls(&mut hints) {
                    // When: label_urls has spent all 26 single-letter labels;
                    // return with the hints already assigned and stop scanning.
                    return (Self { hints, scrollback_evicted }, rows_visited);
                }
                line.clear();
            }
            if let Some(row) = row {
                line.push_row(row_idx, row);
                rows_visited += 1;
            }
        }
        line.continues_below =
            visible_row(grid, view_end).is_some_and(Row::soft_wrapped_from_previous);
        line.label_urls(&mut hints);
        (Self { hints, scrollback_evicted }, rows_visited)
    }

    /// The scrollback-relative row `hint` occupies in a grid that has now evicted
    /// `scrollback_evicted` history rows in its lifetime; `None` once its own row was evicted.
    pub fn hint_row_now(&self, hint: &QuickSelectHint, scrollback_evicted: u64) -> Option<usize> {
        let evicted_since = scrollback_evicted.saturating_sub(self.scrollback_evicted);
        let evicted_since = usize::try_from(evicted_since).ok()?;
        hint.row.checked_sub(evicted_since)
    }

    /// Text captured for a hint key, matched without regard to case.
    pub fn text_for_hint(&self, hint: char) -> Option<&str> {
        self.hints
            .iter()
            .find(|entry| entry.hint.eq_ignore_ascii_case(&hint))
            .map(|entry| entry.text.as_str())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyModeState {
    pub cursor: (usize, usize),
    pub anchor: Option<(usize, usize)>,
    pub mode: CopyMode,
    pub quick_select: Option<QuickSelectState>,
    pub read_only: bool,
}

impl CopyModeState {
    /// Copy-mode state starting at `pos` that is allowed to select.
    pub fn new_at(pos: (usize, usize)) -> Self {
        Self {
            cursor: pos,
            anchor: None,
            mode: CopyMode::Cursor,
            quick_select: None,
            read_only: false,
        }
    }

    /// Copy-mode state starting at `pos` that browses without selecting.
    ///
    /// The cursor still roams for reading, but `start_select` is inert and
    /// `selected_range` stays `None`.
    pub fn read_only_at(pos: (usize, usize)) -> Self {
        Self {
            cursor: pos,
            anchor: None,
            mode: CopyMode::Cursor,
            quick_select: None,
            read_only: true,
        }
    }

    /// Whether this state only browses and never yields a selected range.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Step the cursor one column left, stopping at the first column.
    pub fn move_left(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.0 = self.cursor.0.saturating_sub(1);
    }

    /// Step the cursor one column right, stopping at the last column.
    pub fn move_right(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.0 = (self.cursor.0 + 1).min(max_col(grid));
    }

    /// Step the cursor one row up, stopping at the topmost row.
    pub fn move_up(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.1 = self.cursor.1.saturating_sub(1);
    }

    /// Step the cursor one row down, stopping at the bottom row.
    pub fn move_down(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.1 = (self.cursor.1 + 1).min(max_row(grid));
    }

    /// Move the cursor to the start of the next word, or to the final cell
    /// when no further word begins.
    pub fn move_word_fwd(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        let mut pos = self.cursor;
        let current_is_word = char_at(grid, pos).is_some_and(is_word_char);

        loop {
            let Some(next) = next_pos(grid, pos) else {
                // When: next_pos runs off the end of the grid; park the cursor
                // on the final cell rather than leaving it mid-scan.
                self.cursor = (max_col(grid), max_row(grid));
                return;
            };
            pos = next;
            let cell_char = char_at(grid, pos);
            if current_is_word && cell_char.is_some_and(|character| !is_word_char(character)) {
                // When: current_is_word held at the start and the scan has now
                // left that word; break to hunt for the next word start.
                break;
            }
            if !current_is_word && cell_char.is_some_and(is_word_char) {
                // When: current_is_word was false, so the first word cell met
                // is already the destination.
                self.cursor = pos;
                return;
            }
        }

        while let Some(next) = next_pos(grid, pos) {
            pos = next;
            if char_at(grid, pos).is_some_and(is_word_char) {
                // When: char_at reaches the first word cell after the gap; that
                // cell begins the next word.
                self.cursor = pos;
                return;
            }
        }
        self.cursor = (max_col(grid), max_row(grid));
    }

    /// Move the cursor back to the first cell of the word at or before it.
    pub fn move_word_back(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        let mut pos = self.cursor;

        while let Some(prev) = prev_char_pos(grid, pos) {
            pos = prev;
            if char_at(grid, pos).is_some_and(is_word_char) {
                // When: char_at meets the nearest word cell behind the cursor;
                // stop skipping and start walking to that word's first cell.
                break;
            }
        }

        while let Some(prev) = prev_char_pos(grid, pos) {
            if !char_at(grid, prev).is_some_and(is_word_char) {
                // When: char_at shows prev lies outside the word, so the cell
                // already reached is its first.
                break;
            }
            pos = prev;
        }
        self.cursor = pos;
    }

    /// Move the cursor to the first column of its row.
    pub fn move_line_start(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.0 = 0;
    }

    /// Move the cursor to the last non-blank column of its row, or to the last
    /// column when the row holds no text.
    pub fn move_line_end(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        let row = visible_row(grid, self.cursor.1);
        let last = row.and_then(last_non_blank_col).unwrap_or_else(|| max_col(grid));
        self.cursor.0 = last.min(max_col(grid));
    }

    /// Move the cursor to the topmost row, keeping its column in range.
    pub fn move_top(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.1 = 0;
        self.cursor.0 = self.cursor.0.min(max_col(grid));
    }

    /// Move the cursor to the bottom row, keeping its column in range.
    pub fn move_bottom(&mut self, grid: &Grid) {
        self.clamp_to_grid(grid);
        self.cursor.1 = max_row(grid);
        self.cursor.0 = self.cursor.0.min(max_col(grid));
    }

    /// Begin a selection anchored at the cursor, or keep an existing anchor.
    pub fn start_select(&mut self) {
        if self.read_only {
            // When: read_only marks a browse-only state; leave anchor and mode
            // untouched so a selection never begins.
            return;
        }
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        self.mode = CopyMode::Select;
    }

    /// Selected span as an ordered `(start, end)` pair, or `None` when this
    /// state has no anchor or refuses to select.
    pub fn selected_range(&self) -> Option<((usize, usize), (usize, usize))> {
        if self.read_only {
            // When: read_only marks a browse-only state; report no span even if
            // an anchor was set before the state became browse-only.
            return None;
        }
        let anchor = self.anchor?;
        let mut start = anchor;
        let mut end = self.cursor;
        if (start.1, start.0) > (end.1, end.0) {
            std::mem::swap(&mut start, &mut end);
        }
        Some((start, end))
    }

    fn clamp_to_grid(&mut self, grid: &Grid) {
        self.cursor.0 = self.cursor.0.min(max_col(grid));
        self.cursor.1 = self.cursor.1.min(max_row(grid));
    }
}

fn max_col(grid: &Grid) -> usize {
    grid.cols.saturating_sub(1) as usize
}

fn max_row(grid: &Grid) -> usize {
    grid.scrollback_len().saturating_add(grid.rows as usize).saturating_sub(1)
}

fn visible_row(grid: &Grid, row: usize) -> Option<&Row> {
    let scrollback_len = grid.scrollback_len();
    if row < scrollback_len {
        grid.scrollback_row(row)
    } else {
        // When: row sits at or past scrollback_len, so it addresses the live screen;
        // rebase it to a screen-relative index before indexing.
        let live = row - scrollback_len;
        (live < grid.rows as usize).then(|| grid.row(live as u16))
    }
}

fn char_at(grid: &Grid, pos: (usize, usize)) -> Option<char> {
    let row = visible_row(grid, pos.1)?;
    let cell = row.get(pos.0)?;
    (!cell.flags.contains(CellFlags::WIDE_CONT)).then_some(cell.ch)
}

fn next_pos(grid: &Grid, pos: (usize, usize)) -> Option<(usize, usize)> {
    let col = pos.0 + 1;
    if col < grid.cols as usize {
        Some((col, pos.1))
    } else if pos.1 < max_row(grid) {
        // When: the step left the row width behind but pos is above max_row;
        // wrap onto the first column of the row below.
        Some((0, pos.1 + 1))
    } else {
        // When: pos already sits in the final column of max_row, so no
        // following cell exists.
        None
    }
}

fn prev_pos(grid: &Grid, pos: (usize, usize)) -> Option<(usize, usize)> {
    if pos.0 > 0 {
        Some((pos.0 - 1, pos.1))
    } else if pos.1 > 0 {
        // When: pos sits in column zero while rows remain above; wrap onto the
        // last column of the preceding row.
        Some((max_col(grid), pos.1 - 1))
    } else {
        // When: pos is the grid origin, so no earlier cell exists to step onto.
        None
    }
}

/// The cell before `pos` where a character starts, stepping over the second half of a wide one.
fn prev_char_pos(grid: &Grid, pos: (usize, usize)) -> Option<(usize, usize)> {
    let prev = prev_pos(grid, pos)?;
    let continues = visible_row(grid, prev.1)
        .and_then(|row| row.get(prev.0))
        .is_some_and(|cell| cell.flags.contains(CellFlags::WIDE_CONT));
    if continues {
        prev_pos(grid, prev)
    } else {
        // When: the cell does not `continues` a wide character, a character starts there.
        Some(prev)
    }
}

fn is_word_char(character: char) -> bool {
    character == '_' || character.is_alphanumeric()
}

fn last_non_blank_col(row: &Row) -> Option<usize> {
    row.iter().enumerate().rev().find_map(|(idx, cell)| {
        (!cell.flags.contains(CellFlags::WIDE_CONT) && cell.ch != ' ').then_some(idx)
    })
}
/// The displayed rows of one wrapped line, joined for scanning.
#[derive(Default)]
struct LogicalLine<'grid> {
    text: String,
    /// Each row's scrollback-absolute index, its cells, and where its text starts in `text`.
    rows: Vec<(usize, &'grid Row, usize)>,
    /// The line goes on in a row below the view, which is never read.
    continues_below: bool,
}

impl<'grid> LogicalLine<'grid> {
    fn clear(&mut self) {
        self.text.clear();
        self.rows.clear();
    }

    fn push_row(&mut self, row_idx: usize, row: &'grid Row) {
        self.rows.push((row_idx, row, self.text.len()));
        append_row_text(row, &mut self.text);
    }

    /// Give each URL in the line the next hint; false once a URL finds no hint left.
    fn label_urls(&self, hints: &mut Vec<QuickSelectHint>) -> bool {
        for url_match in find_urls(&self.text) {
            if self.continues_below && self.reaches_the_end(url_match.start, url_match.end) {
                // When: the URL runs to the end of a line that continues_below, its rest may be
                // hidden, and a hint must never copy a shortened address.
                continue;
            }
            let Some(hint) = nth_hint(hints.len()) else {
                // When: nth_hint has no label left, the caller stops scanning.
                return false;
            };
            // `url_match.start`/`url_match.end` are byte offsets into the joined text. The hint's
            // `col_*` fields are consumed downstream as grid columns, so
            // map through cell widths rather than a raw `char` count:
            // wide cells span two columns and combining marks live in a
            // lead cell's `extras()`, so a byte count and a grid column
            // diverge whenever either precedes the URL.
            let first =
                self.rows.partition_point(|(_, _, text_start)| *text_start <= url_match.start) - 1;
            let (row_idx, row, text_start) = self.rows[first];
            // A URL that leaves its first row covers that row to its last column.
            let row_end = self.rows.get(first + 1).map_or(self.text.len(), |next| next.2);
            let last_byte = url_match.end.min(row_end) - 1;
            hints.push(QuickSelectHint {
                hint,
                row: row_idx,
                col_start: byte_to_grid_col(row, url_match.start - text_start),
                col_end: byte_to_grid_col(row, last_byte - text_start),
                text: url_match.url,
            });
        }
        true
    }

    /// Whether the URL found at `start..end` would grow if the line went on: one more URL character
    /// after the text extends it, so nothing in the text ended it. Closing punctuation the scan
    /// trimmed counts as unfinished too, and so does a URL already at the scanner's length limit,
    /// where the longer one is refused.
    fn reaches_the_end(&self, start: usize, end: usize) -> bool {
        if self.text[end..].contains(char::is_whitespace) {
            // When: text after end contains whitespace, the URL ended before the line's end.
            return false;
        }
        let longer = format!("{}a", &self.text[start..]);
        find_urls(&longer).first().is_none_or(|url_match| url_match.end > end - start)
    }
}

/// Append `row`'s text to `text`.
fn append_row_text(row: &Row, text: &mut String) {
    for cell in row.iter() {
        if cell.flags.contains(CellFlags::WIDE_CONT) {
            // When: cell is the trailing half of a wide glyph; its lead cell
            // already emitted the text, so emitting again would duplicate it.
            continue;
        }
        text.push(cell.ch);
        if let Some(extras) = cell.extras() {
            text.push_str(extras);
        }
    }
}

fn nth_hint(idx: usize) -> Option<char> {
    (idx < 26).then(|| (b'a' + idx as u8) as char)
}

/// Number of UTF-8 bytes a cell contributes to [`append_row_text`]: its lead
/// `char` plus any combining marks stored in `extras()`.
fn cell_text_len(cell: &Cell) -> usize {
    cell.ch.len_utf8() + cell.extras().map_or(0, str::len)
}

/// Map a byte offset in one row's [`append_row_text`] text back to the grid column of
/// the cell that produced that byte. `WIDE_CONT` cells emit no text but still
/// occupy a column, so this walks the row cell-by-cell keeping a byte cursor
/// and a column cursor in lock-step. Offsets past the emitted text clamp to
/// the last lead column, mirroring `saturating` movement elsewhere.
fn byte_to_grid_col(row: &Row, byte: usize) -> usize {
    let mut acc = 0usize;
    let mut last_lead = 0usize;
    for (col, cell) in row.iter().enumerate() {
        if cell.flags.contains(CellFlags::WIDE_CONT) {
            // When: cell continues a wide glyph and contributed no bytes, so
            // advance the column without moving the byte cursor.
            continue;
        }
        last_lead = col;
        let next = acc + cell_text_len(cell);
        if byte < next {
            // When: byte falls inside the text this cell emitted, so col is the
            // column that produced it.
            return col;
        }
        acc = next;
    }
    last_lead
}

#[cfg(test)]
#[path = "copy_mode_tests.rs"]
mod copy_mode_tests;
