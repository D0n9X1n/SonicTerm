//! Moving the primary screen's rows when its size changes: to a new width and to a new height.
//!
//! A line longer than the screen is wide is stored as several rows, each but the first marked as a
//! continuation. A new width joins such rows and splits them again, so narrowing the screen cuts
//! nothing and widening it brings the line back. A row whose line fits both widths is moved as it is,
//! which keeps a window drag over a long history cheap. The others are read cell by cell into one row
//! at a time, so no more than that is ever expanded.
//!
//! A new height only moves the boundary between history and the screen.

use super::*;
use crate::history::History;

/// What holds the other end of a grid that is resized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHost {
    /// A pseudoterminal: only this grid knows what is on the screen, and a shell that marks its prompt
    /// draws it again.
    Pty,
    /// A Windows pseudoconsole. It keeps a copy of the screen without history and moves the rows of
    /// that copy itself, so this grid must move its own the same way.
    Console,
}

/// A cell of the primary screen that something outside the grid names, for a resize to move with its
/// text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellAnchor {
    /// The absolute row. Rows the resize itself evicts are not subtracted; they advance
    /// [`Grid::scrollback_evicted`], as any other eviction does. `None` once the cell was cut off.
    pub row: Option<u64>,
    /// The column.
    pub col: u16,
    /// Whether `col` is the column after some text, which may be the one past a full row. It is further out
    /// where that text was cut, on a prompt row that its shell draws again.
    pub past_end: bool,
    /// Whether the row counts by itself, so that it is still named when a clip cuts the cell off. The column
    /// is then the last one there is.
    pub keeps_row: bool,
}

impl CellAnchor {
    /// The cell at absolute row `row` and column `col`.
    pub fn cell(row: u64, col: u16) -> Self {
        Self { row: Some(row), col, past_end: false, keeps_row: false }
    }

    /// The place after the text before column `col` of absolute row `row`.
    pub fn after(row: Option<u64>, col: u16) -> Self {
        Self { row, col, past_end: true, keeps_row: false }
    }

    /// Absolute row `row` itself, whatever its first cell is.
    pub fn row(row: Option<u64>) -> Self {
        Self { row, col: 0, past_end: false, keeps_row: true }
    }
}

/// The anchors a resize moves: old cells, visited in row order, and the new cell of each.
struct Anchors {
    old: Vec<CellAnchor>,
    new: Vec<CellAnchor>,
    /// Indices of the anchors that name a row, by row and column.
    order: Vec<usize>,
    visited: usize,
    cols: u16,
}

/// Where the cursor's anchor is. The cell under the cursor counts as text, so it keeps its distance
/// from the text before it.
const CURSOR: usize = 0;
/// The anchor of the screen's first cell.
const TOP: usize = 1;
/// Anchors a resize always has: the two above.
const OWN_ANCHORS: usize = 2;

impl Anchors {
    fn new(old: Vec<CellAnchor>, cols: u16) -> Self {
        let mut order: Vec<_> = (0..old.len()).filter(|&index| old[index].row.is_some()).collect();
        order.sort_unstable_by_key(|&index| (old[index].row, old[index].col));
        let new = old.iter().map(|anchor| CellAnchor { row: None, ..*anchor }).collect();
        Self { old, new, order, visited: 0, cols }
    }

    /// The anchors on old row `row`. Rows are asked for in order.
    fn on_row(&mut self, row: u64) -> std::ops::Range<usize> {
        let start = self.visited;
        while self.order.get(self.visited).is_some_and(|&index| self.old[index].row == Some(row)) {
            self.visited += 1;
        }
        start..self.visited
    }

    /// Columns of a row that the cursor needs, if it is one of `here`.
    fn cursor_columns(&self, here: &std::ops::Range<usize>) -> usize {
        let cursor = self.old[CURSOR];
        let on_row = self.order[here.clone()].contains(&CURSOR);
        usize::from(on_row) * (usize::from(cursor.col) + usize::from(!cursor.past_end))
    }

    /// Move an anchor to column `col` of new row `row`, or to the last place that row has.
    fn place(&mut self, index: usize, row: u64, col: usize) {
        let anchor = &mut self.new[index];
        let last = self.cols - u16::from(!anchor.past_end);
        anchor.row = Some(row);
        anchor.col = u16::try_from(col).map_or(last, |col| col.min(last));
    }

    /// Move the anchors `here` to new row `row` without changing their columns. On a row that is clipped,
    /// the cells from `cut_from` on take their anchors along.
    fn place_unmoved(&mut self, here: std::ops::Range<usize>, row: u64, cut_from: Option<u16>) {
        for place in here {
            let index = self.order[place];
            let old = self.old[index];
            if let Some(cut) = cut_from.filter(|_| !old.keeps_row) {
                // When: `cut_from` is known, columns stay, and one past the last tells that text was cut. A
                // cell from `cut` on is gone.
                if old.past_end || old.col < cut {
                    self.new[index] = CellAnchor { row: Some(row), ..old };
                }
                continue;
            }
            self.place(index, row, usize::from(old.col));
        }
    }
}

/// Where rewrapped rows go. The last ones wait until it is certain whether the new screen shows them, so
/// history gives up only what it cannot hold, and never more than a screen of rows waits.
struct Rewrapped {
    history: History,
    /// The rows below `history`, for the screen.
    waiting: VecDeque<RowSlot>,
    /// Rows history may hold.
    limit: usize,
    /// Rows the new screen has.
    height: u64,
    evicted: u64,
    /// Rows made so far, evicted and cut ones included.
    rows: u64,
    /// The row after the last one with text or the cursor.
    text_end: u64,
    /// Rows made from history, which are stored compactly.
    compact_rows: u64,
    content_seq: u64,
    /// An emptied row buffer.
    spare: Vec<Cell>,
}

impl Rewrapped {
    /// Add a row below the others. `cursor` is the cursor's new row, once that is known.
    fn push(&mut self, slot: RowSlot, from_history: bool, has_text: bool, cursor: Option<u64>) {
        let row = self.rows;
        self.rows += 1;
        self.compact_rows += u64::from(from_history);
        if has_text || cursor.is_none() {
            // The cursor's row is still to come while `cursor` is unknown, so the text ends below this row.
            self.text_end = self.rows;
        }
        // The screen starts at the cursor's row at the latest, so rows a screen below it are cut.
        if cursor.is_none_or(|cursor| row < cursor + self.height) {
            self.waiting.push_back(slot);
        }
        // It starts no higher than this, whatever else follows.
        let top = self.text_end.saturating_sub(self.height).min(cursor.unwrap_or(u64::MAX));
        while self.evicted + (self.history.len() as u64) < top {
            let Some(slot) = self.waiting.pop_front() else {
                // When: pop_front finds no row, all of them are history already.
                break;
            };
            self.retire(slot);
        }
    }

    /// Move a row into history, or let it go if history holds none.
    fn retire(&mut self, mut slot: RowSlot) {
        let row = self.evicted + self.history.len() as u64;
        if self.history.len() >= self.limit {
            // When: history.len() is at `limit`, its oldest row goes for this one.
            self.evicted += 1;
            if self.history.pop_front().is_none() {
                // When: pop_front finds no row, `limit` is zero and the row itself goes.
                return;
            }
        }
        if row >= self.compact_rows {
            if let Some(line) = slot.unique() {
                let mut buffers = RowBuffers::default();
                line.settle_text(&mut buffers);
                self.compact(line);
            }
        }
        self.history.push_back(slot);
    }

    fn compact(&mut self, line: &mut Line) {
        if let Some(ejected) = line.compact_for_history(&mut None, &mut RowBuffers::default()) {
            self.spare = ejected.cells;
        }
    }

    /// Store a new row. One from history is stored compactly at once.
    fn push_line(&mut self, mut line: Line, from_history: bool, cursor: Option<u64>) {
        line.set_content_seq(self.content_seq);
        if from_history {
            self.compact(&mut line);
            line.pack_cold();
        }
        self.push(RowSlot::Owned(line), from_history, true, cursor);
    }
}

/// The new row that a line's cells are being copied to.
struct OpenRow {
    cells: Vec<Cell>,
    width: usize,
    from_history: bool,
    /// The row continues the one above it.
    continues: bool,
    /// The row above has a blank last column, because the wide character this row starts with did not
    /// fit there.
    pads_previous: bool,
}

impl OpenRow {
    /// Finish this row and start the next one of the same line.
    fn wrap(&mut self, from_history: bool, anchors: &Anchors, out: &mut Rewrapped) {
        let padded = self.cells.len() < self.width;
        self.finish(anchors, out);
        self.from_history = from_history;
        self.continues = true;
        self.pads_previous = padded;
    }

    fn finish(&mut self, anchors: &Anchors, out: &mut Rewrapped) {
        self.cells.resize(self.width, Cell::default());
        let mut spare = std::mem::take(&mut out.spare);
        spare.clear();
        spare.reserve_exact(self.width);
        let mut line = Line::from_flat(std::mem::replace(&mut self.cells, spare));
        line.set_soft_wrapped_from_previous(self.continues);
        if self.pads_previous {
            line.set_wrap_padded();
        }
        out.push_line(line, self.from_history, anchors.new[CURSOR].row);
    }

    /// Copy the first `end` cells of `row`, wrapping where the new width asks for it, and move its
    /// anchors with them.
    fn append(&mut self, row: &OldRow<'_>, end: usize, anchors: &mut Anchors, out: &mut Rewrapped) {
        let line = row.line;
        let mut places = row.anchors.clone();
        let mut cells = line.get_range(0, end);
        let mut column = 0;
        while let Some(cell) = cells.next() {
            let second = cell
                .flags
                .contains(CellFlags::WIDE)
                .then(|| line.get(column + 1))
                .flatten()
                .filter(|next| next.flags.contains(CellFlags::WIDE_CONT) && column + 1 < end);
            // On a screen one column wide, a wide character takes that column.
            let wide = second.is_some() || cell.flags.contains(CellFlags::NARROWED);
            let columns = if wide && self.width > 1 { 2 } else { 1 };
            if self.cells.len() + columns > self.width {
                self.wrap(row.from_history, anchors, out);
            }
            while let Some(&index) = anchors.order[places.clone()].first() {
                let offset = usize::from(anchors.old[index].col) - column;
                if offset > usize::from(second.is_some()) {
                    // When: `offset` is past this character, its anchor belongs to a later one.
                    break;
                }
                anchors.place(index, out.rows, self.cells.len() + offset.min(columns - 1));
                places.start += 1;
            }
            let mut lead = cell.clone();
            if second.is_some() {
                cells.next();
                column += 1;
            }
            if wide {
                lead.flags.set(CellFlags::WIDE, columns == 2);
                lead.flags.set(CellFlags::NARROWED, columns == 1);
            }
            let second =
                (columns == 2).then(|| second.cloned().unwrap_or_else(|| second_half(&lead)));
            self.cells.push(lead);
            self.cells.extend(second);
            column += 1;
        }
        // Anchors behind the copied cells: in the blank end of the line, or on padding before its next row.
        for &index in &anchors.order[places].to_vec() {
            let blanks = usize::from(anchors.old[index].col) - end;
            if !row.ends_line && self.cells.len() == self.width && !anchors.old[index].past_end {
                anchors.place(index, out.rows + 1, 0);
            } else {
                // When: ends_line holds or the new row has room, the anchor keeps its distance to the text.
                let blanks = if row.ends_line { blanks } else { 0 };
                anchors.place(index, out.rows, self.cells.len() + blanks);
            }
        }
    }
}

/// The cell behind the wide `lead`, which has its look and link and no character.
fn second_half(lead: &Cell) -> Cell {
    let mut second = lead.clone();
    second.ch = ' ';
    second.set_extras(None);
    second.flags.remove(CellFlags::WIDE);
    second.flags.insert(CellFlags::WIDE_CONT);
    second
}

/// An old row whose cells are copied.
struct OldRow<'line> {
    line: &'line Line,
    from_history: bool,
    /// No later row continues it.
    ends_line: bool,
    /// Its anchors, as [`Anchors::on_row`] gives them.
    anchors: std::ops::Range<usize>,
}

#[cfg(test)]
thread_local! {
    /// Old rows whose cells a rewrap copied on this thread.
    pub(super) static COPIED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Grid {
    /// Resize the grid to `cols × rows` for a [`ResizeHost::Pty`]; see [`Self::resize_for`].
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.resize_for(ResizeHost::Pty, cols, rows, &mut []);
    }

    /// Resize the grid to `cols × rows`, moving `anchors` with their text.
    ///
    /// The primary screen, shown or saved, keeps all its text. A new width wraps its lines, history's
    /// included, again. A lower height cuts blank rows below the text first and then moves rows from the
    /// top into history, but never the cursor's row. A higher one takes rows back from history if the
    /// text reached the bottom, except for a console, which knows no history. The alternate screen is
    /// clipped or padded, since its program draws it again.
    pub fn resize_for(
        &mut self,
        host: ResizeHost,
        cols: u16,
        rows: u16,
        anchors: &mut [CellAnchor],
    ) {
        let (cols, rows) = bounded_grid_size(u64::from(cols), u64::from(rows));
        if cols == self.cols && rows == self.rows {
            // When: `cols` and `rows` are unchanged, a pending wrap stands too: the next character still
            // belongs on the next row, and a combining mark on the last one written.
            return;
        }
        let shown_alt = self.is_alt();
        // The pinned run is kept on the outer grid, and names rows of the primary screen by their
        // lifetime number, which a resize only changes for the rows it moves.
        let first_line = self.primary_screen().first_line();
        let run = self.pinned_run.filter(|run| !run.alt);
        let run_anchor = |token: Option<RowToken>, col| {
            CellAnchor::after(token.and_then(|token| token.line.checked_sub(first_line)), col)
        };
        let mut moved: Vec<_> = anchors.to_vec();
        moved.extend(run.iter().flat_map(|run| {
            [run_anchor(run.output_start, run.output_start_col), run_anchor(run.end, run.end_col)]
        }));
        if let Some(primary) = self.alt_screen.as_mut() {
            primary.resize_primary(host, cols, rows, false, &mut moved);
            self.resize_alternate(cols, rows);
        } else {
            // When: alt_screen is absent, this grid is the primary screen.
            self.resize_primary(host, cols, rows, true, &mut moved);
        }
        debug_assert_eq!(shown_alt, self.is_alt());
        let (ours, run_ends) = moved.split_at(anchors.len());
        anchors.copy_from_slice(ours);
        if let (Some(run), [output_start, end]) = (self.pinned_run.as_mut(), run_ends) {
            let token = |anchor: &CellAnchor| {
                anchor.row.map(|row| RowToken { line: first_line + row, alt: false })
            };
            (run.output_start, run.output_start_col) =
                (token(output_start), output_start.col.min(cols));
            (run.end, run.end_col) = (token(end), end.col.min(cols));
        }
        self.take_saved_evictions();
        self.enforce_retained_capacity_budget();
        self.bump();
    }

    /// The lifetime number of the oldest row held; see [`RowToken`].
    fn first_line(&self) -> u64 {
        self.lines_scrolled.saturating_sub(self.scrollback.len() as u64)
    }

    /// Clip or pad the alternate screen.
    fn resize_alternate(&mut self, cols: u16, rows: u16) {
        self.clear_pending_wrap();
        self.lose_input_right_of(cols);
        self.cut_marks_below(self.scrollback.len() as u64 + u64::from(rows));
        self.visible.truncate(usize::from(rows));
        // Rows cut at another width no longer continue each other.
        let cut_rows = usize::from(rows) * usize::from(cols != self.cols);
        self.clear_soft_wraps_in_visible_range(0, cut_rows);
        for row in &mut self.visible {
            row.resize_to_cols(cols);
        }
        self.finish_resize(cols, rows);
        self.cursor.row = self.cursor.row.min(rows - 1);
        self.cursor.col = self.cursor.col.min(cols - 1);
    }

    /// Resize a primary screen. `shown` is false for one saved below the alternate screen.
    fn resize_primary(
        &mut self,
        host: ResizeHost,
        cols: u16,
        rows: u16,
        shown: bool,
        anchors: &mut [CellAnchor],
    ) {
        let used = self.used_rows();
        let text_reached_bottom = used == self.rows;
        let history = self.scrollback.len() as u64;
        let evicted = self.scrollback_evicted;
        let (mut top, mut text_end, mut cursor) =
            (history, history + u64::from(used), (self.cursor_absolute_row(), self.cursor.col));
        if cols != self.cols {
            let shell_rows = self.shell_redrawn_from().filter(|_| shown && host == ResizeHost::Pty);
            if shell_rows.is_some() {
                self.lose_input_right_of(cols);
            }
            let mut moved = self.anchors_with(anchors, cols);
            let (end, gone) = self.rewrap(cols, rows, shell_rows.unwrap_or(u64::MAX), &mut moved);
            text_end = end;
            top = moved.new[TOP].row.expect("a screen has a first row");
            let place = moved.new[CURSOR];
            cursor = (place.row.expect("the cursor is on the screen"), place.col);
            self.take_anchors(&moved, anchors);
            self.note_evicted(gone);
        }
        // From here on rows are counted without the ones evicted so far.
        let gone = self.scrollback_evicted - evicted;
        let (top, text_end, cursor_row) =
            (top.saturating_sub(gone), text_end - gone, cursor.0 - gone);
        let lowest_top = text_end.saturating_sub(u64::from(rows));
        // The console never moves a row back out of history, and neither does a screen with blank
        // rows at its end, such as a cleared one.
        let top = if text_reached_bottom && host == ResizeHost::Pty {
            lowest_top
        } else {
            // When: the text ends above the bottom or `host` is a Console, the screen's first row stays
            // first if the text still fits.
            lowest_top.max(top)
        };
        let top = top.min(cursor_row);
        self.move_top_to(top as usize);
        self.cursor.row = (cursor_row - top) as u16;
        // A row that was full before the resize still owes its wrap only if it is full now.
        self.pending_wrap &= cursor.1 == cols;
        self.wrote_last_column = false;
        self.cursor.col = cursor.1.min(cols - u16::from(!self.pending_wrap));
        let bottom = self.scrollback.len() as u64 + u64::from(rows);
        self.cut_marks_below(bottom);
        let gone = self.scrollback_evicted - evicted;
        for anchor in anchors {
            anchor.row = anchor.row.filter(|row| *row < bottom + gone);
        }
        compact_scrollback_capacity(&mut self.scrollback);
        self.visible.truncate(usize::from(rows));
        self.finish_resize(cols, rows);
    }

    /// Pad the screen to its new size and mark all of it changed.
    fn finish_resize(&mut self, cols: u16, rows: u16) {
        while self.visible.len() < usize::from(rows) {
            self.visible.push_back(make_row(cols));
        }
        self.cols = cols;
        self.rows = rows;
        self.size_generation = self.size_generation.saturating_add(1);
        // Waiting buffers have the old width.
        self.row_buffers = RowBuffers::default();
        // Slots of a larger screen count against the memory budget, and history would pay for them.
        self.visible.shrink_to(usize::from(rows));
        self.row_content_seq.shrink_to(usize::from(rows));
        self.dirty_rows.resize(usize::from(rows), true);
        self.dirty_stamps.resize(usize::from(rows), 0);
        self.row_content_seq.resize(usize::from(rows), self.content_seq);
        self.mark_all();
        self.content_changed_all();
    }

    /// The rows from which a shell that marks its prompt draws that prompt again after a resize. It
    /// counts them by the old width, so they must stay the rows they are. A shell that marks where
    /// input starts also marks where output does, so no output is taken for a prompt.
    fn shell_redrawn_from(&self) -> Option<u64> {
        let editing = matches!(self.semantic.mode, SemanticMode::Input { .. });
        let prompt = self.semantic.anchor.filter(|_| editing)?;
        match self.semantic.options.redraw {
            PromptRedraw::Off => None,
            PromptRedraw::Full => Some(prompt),
            PromptRedraw::LastLine => {
                let mut row = self.cursor_absolute_row();
                while row > prompt
                    && self.row_at_abs(row).is_some_and(Line::soft_wrapped_from_previous)
                {
                    row -= 1;
                }
                Some(row.max(prompt))
            }
        }
    }

    /// Every cell a rewrap must move: the cursor, the first row, `outside`, and the marks this grid holds.
    fn anchors_with(&self, outside: &[CellAnchor], cols: u16) -> Anchors {
        // Past the last column the cursor owes a wrap, or was left there by a scroll that cancelled it.
        let col = self.physical_cursor_col() + u16::from(self.pending_wrap);
        let mut old = vec![CellAnchor::row(Some(self.scrollback.len() as u64)); OWN_ANCHORS];
        let cursor_row = Some(self.cursor_absolute_row());
        old[CURSOR] =
            CellAnchor { row: cursor_row, col, past_end: self.pending_wrap, keeps_row: true };
        old.extend_from_slice(outside);
        for prompt in &self.prompts {
            let (input_row, input_col) = prompt.input_start.unzip();
            let input = CellAnchor::cell(0, input_col.unwrap_or(0));
            old.extend([
                CellAnchor::row(prompt.start_row),
                CellAnchor { row: input_row, ..input },
                CellAnchor::after(prompt.output_start_row, prompt.output_start_col),
                CellAnchor::after(prompt.end_row, prompt.end_col),
            ]);
        }
        let semantic = [self.semantic.anchor, self.semantic.last_secondary_row];
        old.extend(semantic.map(CellAnchor::row));
        Anchors::new(old, cols)
    }

    /// Store what [`Self::anchors_with`] collected at its new places.
    fn take_anchors(&mut self, moved: &Anchors, outside: &mut [CellAnchor]) {
        let (ours, marks) = moved.new[OWN_ANCHORS..].split_at(outside.len());
        outside.copy_from_slice(ours);
        let (prompts, semantic) = marks.split_at(marks.len() - 2);
        for (prompt, places) in self.prompts.iter_mut().zip(prompts.as_chunks::<4>().0) {
            prompt.start_row = places[0].row;
            prompt.input_start = places[1].row.map(|row| (row, places[1].col));
            (prompt.output_start_row, prompt.output_start_col) =
                (places[2].row, places[2].col.min(moved.cols));
            (prompt.end_row, prompt.end_col) = (places[3].row, places[3].col.min(moved.cols));
        }
        self.semantic.anchor = semantic[0].row;
        self.semantic.last_secondary_row = semantic[1].row;
    }

    /// Wrap all rows again at `cols` for a screen of `height` rows. Rows from absolute row `shell_rows` on
    /// are clipped instead. Returns the row after the last one with text or the cursor, and how many rows
    /// had to go because history was full. History then has only rows above the new screen, and
    /// `visible` starts with the rest of them.
    fn rewrap(
        &mut self,
        cols: u16,
        height: u16,
        shell_rows: u64,
        anchors: &mut Anchors,
    ) -> (u64, u64) {
        let width = usize::from(cols);
        let first_line = self.first_line();
        let history = std::mem::take(&mut self.scrollback);
        let history_rows = history.len() as u64;
        let mut out = Rewrapped {
            history: History::with_capacity(history.len()),
            waiting: VecDeque::with_capacity(self.visible.len()),
            limit: self.scrollback_limit,
            height: u64::from(height),
            evicted: 0,
            rows: 0,
            text_end: 0,
            compact_rows: 0,
            content_seq: self.next_content_seq(),
            spare: Vec::new(),
        };
        let screen = std::mem::take(&mut self.visible);
        let mut rows = history.into_slots().chain(screen).zip(0u64..).peekable();
        let mut open: Option<OpenRow> = None;
        // Only in a grid of one column does a row that fits hold a character that wants another.
        let narrow = self.cols == 1;
        while let Some((mut slot, index)) = rows.next() {
            let here = anchors.on_row(index);
            let from_history = index < history_rows;
            let clipped = index >= shell_rows;
            // The row below continues this line, and says whether this row's last column is only padding.
            let next = rows
                .peek()
                .filter(|(_, next)| *next < shell_rows)
                .map(|(slot, _)| slot.read())
                .filter(|next| next.soft_wrapped_from_previous());
            let used = slot.read().text_columns().max(anchors.cursor_columns(&here));
            let narrowed = narrow
                && slot.read().get(0).is_some_and(|cell| cell.flags.contains(CellFlags::NARROWED));
            if clipped || (open.is_none() && next.is_none() && used <= width && !narrowed) {
                // When: the row is `clipped`, or its line fits both widths, the row itself moves.
                anchors.place_unmoved(here, out.rows, clipped.then(|| slot.read().cut_from(cols)));
                slot.resize_to_cols(cols);
                if clipped {
                    slot.set_soft_wrapped_from_previous(false);
                }
                slot.edit().set_content_seq(out.content_seq);
                if let Some(line) = slot.unique().filter(|_| from_history && cols > self.cols) {
                    // A row stored as cells grew with the screen, and all of history would wait like that.
                    out.compact(line);
                    line.pack_cold();
                }
                out.push(slot, from_history, used > 0, anchors.new[CURSOR].row);
                continue;
            }
            #[cfg(test)]
            COPIED_ROWS.set(COPIED_ROWS.get() + 1);
            let line = slot.read();
            let row = OldRow { line, from_history, ends_line: next.is_none(), anchors: here };
            let end = next.map_or(used, |next| line.line_columns(Some(next)));
            let new = open.get_or_insert_with(|| OpenRow {
                cells: Vec::with_capacity(width),
                width,
                from_history,
                continues: line.soft_wrapped_from_previous(),
                pads_previous: line.wrap_padded(),
            });
            new.append(&row, end, anchors, &mut out);
            if row.ends_line {
                // Blanks behind the text can have a color. They are kept where they fit.
                let room = width - new.cells.len();
                new.cells.extend(line.get_range(end, end + room).cloned());
                new.finish(anchors, &mut out);
                open = None;
            }
        }
        self.scrollback = out.history;
        self.visible = out.waiting;
        self.visible_may_wrap = true;
        self.row_content_seq = vec![out.content_seq; self.visible.len()].into();
        // Rows keep their lifetime numbers up to the first one that changed.
        self.lines_scrolled = first_line + out.evicted + self.scrollback.len() as u64;
        (out.text_end, out.evicted)
    }

    /// Move the boundary between history and the screen until history has `top` rows, not counting
    /// those it has to give up meanwhile.
    fn move_top_to(&mut self, top: usize) {
        for _ in self.scrollback.len()..top {
            let (Some(mut row), Some(stamp)) =
                (self.visible.pop_front(), self.row_content_seq.pop_front())
            else {
                // When: pop_front finds no row, the screen has none left to give.
                break;
            };
            self.lines_scrolled = self.lines_scrolled.saturating_add(1);
            if self.scrollback_limit == 0 {
                // When: scrollback_limit is zero, the row goes, and what names a row moves up at once.
                self.note_evicted(1);
                continue;
            }
            // A row's own stamp can be older than the screen's.
            if stamp > row.read().content_seq() {
                row.edit().set_content_seq(stamp);
            }
            if self.scrollback.len() >= self.scrollback_limit {
                drop(self.evict_oldest_row());
            }
            if let Some(line) = row.unique() {
                line.settle_text(&mut self.row_buffers);
                line.compact_for_history(&mut None, &mut self.row_buffers);
            }
            self.scrollback.push_back(row);
        }
        for _ in top..self.scrollback.len() {
            let Some(row) = self.scrollback.pop_back() else {
                // When: pop_back finds no row, history has none left to give.
                break;
            };
            self.lines_scrolled = self.lines_scrolled.saturating_sub(1);
            self.visible_may_wrap |= row.read().soft_wrapped_from_previous();
            self.row_content_seq.push_front(row.read().content_seq());
            self.visible.push_front(row);
        }
    }

    /// Rows from the top of the screen through the last one with text, or the cursor's.
    fn used_rows(&self) -> u16 {
        let last = self.visible.iter().rposition(|row| row.read().text_columns() > 0);
        last.map_or(0, |row| row as u16 + 1).max(self.cursor.row + 1)
    }
}

#[cfg(test)]
#[path = "grid_rewrap_tests.rs"]
mod grid_rewrap_tests;
