//! What a window holds by row and column in one pane, moved with its text when the pane is resized.
//!
//! The selection, a view scrolled into history, the focused search match, copy mode, anchored images
//! and the images and erases the VT worker has yet to apply name cells of the primary screen. A resize
//! wraps its lines again, so each of them goes to the grid as a [`CellAnchor`] before the change and is
//! read back after it, under one parser lock. The alternate screen is clipped, so a cell there only
//! stays or goes. What names a row that was cut goes with it.

use sonicterm_grid::grid::{bounded_grid_size, CellAnchor, CellFlags, Grid, ResizeHost};
use sonicterm_ui::copy_mode::{CopyMode, CopyModeState};
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::{revalidate_selection, Selection};
use sonicterm_vt::vt::Parser;

use super::media::{
    anchor_at, key_of, take_unplaced, trim_inline_images_charged, InlineImageStore,
    SharedInlineMediaCharge, NOWHERE,
};
use super::viewport_anchor::ViewportAnchor;

/// Every pane on Windows runs in a pseudoconsole.
pub(super) const HOST: ResizeHost =
    if cfg!(windows) { ResizeHost::Console } else { ResizeHost::Pty };

/// The holders of cells in one pane.
pub(super) struct CellHolders<'window> {
    pub(super) pane_id: u64,
    pub(super) viewport: (&'window mut ViewportAnchor, &'window mut Option<u64>),
    pub(super) selection: &'window mut Option<Selection>,
    /// The cell a drag of the selection started from.
    pub(super) select_anchor: &'window mut (u64, u16),
    /// The search over this pane.
    pub(super) search: Option<&'window mut SearchState>,
    /// Copy mode, if it is on this pane. It ends when no quick-select label is left.
    pub(super) copy_mode: &'window mut Option<CopyModeState>,
    pub(super) images: &'window InlineImageStore,
    /// What the pane pays for its images.
    pub(super) image_charge: &'window SharedInlineMediaCharge,
}

/// Which holder an anchor belongs to.
#[derive(Clone, Copy)]
enum Holder {
    ViewTop,
    SelectionFirst,
    SelectionLast,
    /// The first or last cell of one row of a block selection.
    BlockEdge,
    DragStart,
    SearchFocus,
    CopyCursor,
    CopyFirst,
    CopyLast,
    /// The end of the text of a row that a range takes to its end.
    RangeText(Range),
    /// A quick-select label, by index, and whether its whole text was shown before. The highlight behind
    /// it stays on the label's row.
    Hint(usize, bool),
    Image(usize),
    /// A cell the VT worker holds, by its place among them.
    Flight(usize),
}

/// A range of text whose cells a resize can cut.
#[derive(Clone, Copy)]
struct Range {
    /// The one in copy mode, not the mouse's.
    in_copy_mode: bool,
    /// The text goes on in the next row, without a line break.
    continues: bool,
}

/// The holders and their cells on one screen, in the same order.
struct Held {
    /// The columns the screen gets, if it gets another number of them.
    new_cols: Option<u16>,
    holders: Vec<Holder>,
    cells: Vec<CellAnchor>,
    /// Columns from each cell's anchor to the cell.
    offsets: Vec<u16>,
}

/// How a screen counts its rows after the resize.
struct Screen {
    /// The line of the row that was its first one before.
    first_line: u64,
    lines_scrolled: u64,
    /// Rows the resize evicted, which the moved cells still count.
    gone: u64,
}

impl Held {
    fn new(new_cols: Option<u16>) -> Self {
        Self { new_cols, holders: Vec::new(), cells: Vec::new(), offsets: Vec::new() }
    }

    fn hold(&mut self, holder: Holder, anchor: CellAnchor, offset: u16) {
        self.holders.push(holder);
        self.cells.push(anchor);
        self.offsets.push(offset);
    }

    /// Hold the cell at `row` and `col` of `grid`. One behind the text of its row, or past a full one, is
    /// no part of the text and keeps its distance to it, also where the screen is too narrow to show it.
    fn hold_cell(&mut self, holder: Holder, grid: &Grid, (row, col): (u64, u16)) {
        let text_end = text_end(grid, row).unwrap_or(col);
        if col < text_end {
            self.hold(holder, CellAnchor::cell(row, col), 0);
        } else {
            // When: `col` is not below `text_end`, the anchor is the end of the text.
            self.hold(holder, CellAnchor::after(Some(row), text_end), col - text_end);
        }
    }

    /// Hold the first cell of a range of text on `grid`. On the second half of a wide character, the range
    /// starts after that character. A screen of one column has no such half, so there it is held by the cell
    /// after it.
    fn hold_first(&mut self, holder: Holder, grid: &Grid, (row, col): (u64, u16)) {
        if self.new_cols != Some(1) || !has_flag(grid, (row, col), CellFlags::WIDE_CONT) {
            self.hold_start(holder, grid, (row, col));
        } else if row_continues(grid, row) && Some(col + 1) == text_end(grid, row) {
            // When: row_continues holds and the text of the row ends here, it goes on in the next one.
            self.hold_cell(holder, grid, (row + 1, 0));
        } else {
            // When: the character is not the last one of a row that goes on, the next column is after it.
            self.hold_cell(holder, grid, (row, col + 1));
        }
    }

    /// Hold the cell a part of a row starts with. On the padding before a wide character, that character
    /// is the first one.
    fn hold_start(&mut self, holder: Holder, grid: &Grid, cell: (u64, u16)) {
        if padding_start(grid, cell).is_some() {
            self.hold(holder, CellAnchor::cell(cell.0, cell.1), 0);
        } else {
            // When: `cell` is not on padding, it is in the text or keeps its distance to it.
            self.hold_cell(holder, grid, cell);
        }
    }

    /// Hold the last cell of a range of text on `grid`. On the padding before a wide character, the range
    /// ends with the text before it, for at a new width that character can follow at once.
    fn hold_last(&mut self, holder: Holder, grid: &Grid, cell: (u64, u16)) {
        let before = padding_start(grid, cell).filter(|_| self.new_cols.is_some());
        self.hold_cell(
            holder,
            grid,
            (cell.0, before.map_or(cell.1, |start| start.saturating_sub(1))),
        );
    }

    /// Hold the end of the text of each row that the range between `ends` takes to its end, as text can be
    /// cut between two ends that stay. Above the screen only a prompt that a shell draws again can be cut.
    fn hold_text(&mut self, in_copy_mode: bool, grid: &Grid, ends: ((u64, u16), (u64, u16))) {
        let (first, last) = ends;
        let screen = grid.scrollback_len() as u64;
        let top = grid.semantic().anchor.map_or(screen, |prompt| prompt.min(screen));
        for row in first.0.max(top)..=last.0 {
            let Some(text_end) = text_end(grid, row) else {
                // When: text_end finds no row, the range ends below the screen.
                break;
            };
            let from = if row == first.0 {
                first.1
            } else {
                // When: `row` is not the first one, the range takes it from its start.
                0
            };
            if from < text_end && (row < last.0 || last.1 >= text_end) {
                // No other holder tells whether the text from here to its end was cut.
                let below = grid.row_at_abs(row + 1).filter(|_| row < last.0);
                let continues = below.is_some_and(|below| {
                    below.soft_wrapped_from_previous() && below.text_columns() > 0
                });
                let holder = Holder::RangeText(Range { in_copy_mode, continues });
                self.hold(holder, CellAnchor::after(Some(row), text_end), 0);
            }
        }
    }

    /// Put each cell its distance behind its anchor again.
    fn add_offsets(&mut self) {
        for (cell, offset) in self.cells.iter_mut().zip(&self.offsets) {
            cell.col = cell.col.saturating_add(*offset);
        }
    }
}

/// Whether the row after absolute row `row` continues its line.
fn row_continues(grid: &Grid, row: u64) -> bool {
    grid.row_at_abs(row + 1).is_some_and(|next| next.soft_wrapped_from_previous())
}

/// The column after the text of absolute row `row`. A row that the next one continues is all text, but for
/// the padding before a wide character.
fn text_end(grid: &Grid, row: u64) -> Option<u16> {
    let line = grid.row_at_abs(row)?;
    let below = grid.row_at_abs(row + 1).filter(|next| next.soft_wrapped_from_previous());
    u16::try_from(below.map_or_else(|| line.text_columns(), |_| line.line_columns(below))).ok()
}

/// The column where the padding before a wide character that wrapped starts, if the cell is on it.
fn padding_start(grid: &Grid, (row, col): (u64, u16)) -> Option<u16> {
    text_end(grid, row).filter(|text_end| row_continues(grid, row) && col >= *text_end)
}

/// Whether the text before `end` of a row is still there, and goes on after it if it `continued`.
fn text_is_whole(grid: &Grid, end: (u64, u16), continued: bool) -> bool {
    let (row, col) = end;
    let more = || row_continues(grid, row) || text_end(grid, row).is_some_and(|end| end > col);
    col <= grid.cols && (!continued || more())
}

/// Whether the cell at `row` and `col` has `flag`.
fn has_flag(grid: &Grid, (row, col): (u64, u16), flag: CellFlags) -> bool {
    let cell = grid.row_at_abs(row).and_then(|line| line.get(usize::from(col)));
    cell.is_some_and(|cell| cell.flags.contains(flag))
}

/// Both ends of a range that a resize moved, if they are in order still.
fn moved_ends([first, last]: [Option<(u64, u16)>; 2]) -> Option<((u64, u16), (u64, u16))> {
    first.zip(last).filter(|(first, last)| first <= last)
}

/// The columns to add to the `last` cell of a range `from_one_column`, whose rows count `gone` evicted ones:
/// one if the cell was all of a wide character and is its first half now.
fn second_half(grid: &Grid, last: (u64, u16), gone: u64, from_one_column: bool) -> u16 {
    let cell = (last.0.saturating_sub(gone), last.1);
    u16::from(from_one_column && has_flag(grid, cell, CellFlags::WIDE))
}

/// The corners of a block selection after its row `edges` moved, with rows of `grid` counted after `gone`
/// evicted ones: `None` unless every row's part of `width` columns is on a row of its own, all below each
/// other in the same columns. Two columns become one if each row's part is a wide character, and two again
/// when the screen is no longer `from_one_column`.
fn block_corners(
    edges: &[CellAnchor],
    width: u16,
    grid: &Grid,
    (gone, from_one_column): (u64, bool),
) -> Option<((u64, u16), (u64, u16))> {
    let rows = edges.as_chunks::<2>().0;
    let ([first, end], [last, _]) = (rows.first()?, rows.last()?);
    let (top, left, right) = (first.row?, first.col, end.col);
    let columns = right.checked_sub(left)? + 1;
    let all_have = |flag| {
        rows.iter()
            .zip(top..)
            .all(|(_, row)| has_flag(grid, (row.saturating_sub(gone), left), flag))
    };
    let whole = rows.iter().zip(top..).all(|([from, to], row)| {
        (from.row, to.row) == (Some(row), Some(row)) && (from.col, to.col) == (left, right)
    });
    let same_text =
        columns == width || ((width, columns) == (2, 1) && whole && all_have(CellFlags::NARROWED));
    let right = right + u16::from(from_one_column && whole && all_have(CellFlags::WIDE));
    (whole && same_text).then_some(((top, left), (last.row?, right)))
}

impl CellHolders<'_> {
    /// Resize the grid of `parser` and move every holder. Returns whether the selection changed.
    pub(super) fn resize(self, parser: &mut Parser, cols: u16, rows: u16) -> bool {
        self.resize_for(HOST, parser, cols, rows)
    }

    /// [`Self::resize`] where `host` is behind the pane.
    pub(super) fn resize_for(
        mut self,
        host: ResizeHost,
        parser: &mut Parser,
        cols: u16,
        rows: u16,
    ) -> bool {
        let grid = parser.grid();
        if (grid.cols, grid.rows) == bounded_grid_size(cols.into(), rows.into()) {
            // When: `cols` and `rows` are the grid's own, no cell moves.
            return false;
        }
        let evicted = grid.scrollback_evicted();
        // The primary screen's cells move with their text. The alternate screen is only clipped.
        let (new_cols, _) = bounded_grid_size(cols.into(), rows.into());
        let changed = (new_cols != grid.cols).then_some(new_cols);
        let (mut primary, mut alternate) = (Held::new(changed), Held::new(changed));
        let (viewport, view_field) = self.viewport;
        viewport.reconcile(view_field, super::viewport_anchor::ViewportBaseline::of(grid));
        if let Some(row) = viewport.primary_row(evicted) {
            primary.hold(Holder::ViewTop, CellAnchor::row(Some(row)), 0);
        }
        let valid =
            self.selection.filter(|selection| !selection.on_alt_screen).and_then(|mut range| {
                (!revalidate_selection(&mut range, self.pane_id, grid)).then_some(range)
            });
        // One cell of a selection can be all of a wide character here. A click selected nothing.
        let one_column = grid.cols == 1;
        let cursor_is_first = self.copy_mode.as_ref().is_some_and(|mode| {
            mode.selected_range().is_some_and(|(first, last)| first == mode.cursor && first != last)
        });
        let from_one_column = one_column && valid.is_some_and(|range| !range.is_empty());
        let mut block = None;
        if let Some(range) = valid {
            let ends = range.normalized();
            if range.block {
                let ((top, left), (bottom, right)) = ends;
                let first = primary.cells.len();
                for row in top..=bottom {
                    primary.hold_start(Holder::BlockEdge, grid, (row, left));
                    primary.hold_last(Holder::BlockEdge, grid, (row, right));
                }
                block = Some((first..primary.cells.len(), right - left + 1));
                for row in top..=bottom {
                    primary.hold_text(false, grid, ((row, left), (row, right)));
                }
            } else {
                // When: `block` is clear, the text between the two ends moves with them.
                primary.hold_first(Holder::SelectionFirst, grid, ends.0);
                primary.hold_last(Holder::SelectionLast, grid, ends.1);
                primary.hold_text(false, grid, ends);
            }
            let anchor = *self.select_anchor;
            if range.contains(anchor.0, anchor.1) {
                if anchor == ends.1 {
                    // A drag that went up or left started from the last cell.
                    primary.hold_last(Holder::DragStart, grid, anchor);
                } else if range.block {
                    // When: `range` is a block, it has all of a character that it starts in the middle of.
                    primary.hold_start(Holder::DragStart, grid, anchor);
                } else {
                    // When: `anchor` is not the last cell, the text it starts goes on after it.
                    primary.hold_first(Holder::DragStart, grid, anchor);
                }
            }
        }
        if let Some((row, col)) = self.search.as_ref().and_then(|search| search.focus_cell(grid)) {
            primary.hold(Holder::SearchFocus, CellAnchor::cell(row, col), 0);
        }
        if let Some(mode) = self.copy_mode.as_ref() {
            let held = if grid.is_alt() { &mut alternate } else { &mut primary };
            let column = |col| u16::try_from(col).unwrap_or(u16::MAX);
            // The cursor stays on its row also when that is clipped before it.
            let (col, row) = mode.cursor;
            held.hold(Holder::CopyCursor, CellAnchor::after(Some(row as u64), column(col)), 0);
            if let Some((first, last)) = mode.selected_range() {
                let ends = [first, last].map(|(col, row)| (row as u64, column(col)));
                let ends = (ends[0], ends[1]);
                held.hold_first(Holder::CopyFirst, grid, ends.0);
                held.hold_last(Holder::CopyLast, grid, ends.1);
                held.hold_text(true, grid, ends);
            }
            if let Some(state) = &mode.quick_select {
                for (index, hint) in state.hints.iter().enumerate() {
                    if let Some(row) = state.hint_row_now(hint, evicted) {
                        let shown = hint.shown_through(grid, row, hint.col_start).is_some();
                        let anchor = CellAnchor::cell(row as u64, column(hint.col_start));
                        held.hold(Holder::Hint(index, shown), anchor, 0);
                    }
                }
            }
        }
        // Images and the worker's cells name lines of either screen. One in neither, such as a line that
        // left history, does not move.
        let first_line = grid.primary_screen().row_token(0).line;
        let first_alt_line = grid.row_token(0).line;
        let is_alt = grid.is_alt();
        let main_grid = grid.primary_screen();
        let screen_rows = u64::from(grid.rows);
        let primary_rows = grid.primary_screen().scrollback_len() as u64 + screen_rows;
        let mut hold_line = |holder, line: u64, col: u16| {
            let row = line.checked_sub(first_line).filter(|row| *row < primary_rows);
            let alt = line.checked_sub(first_alt_line).filter(|row| is_alt && *row < screen_rows);
            if let Some(row) = row {
                primary.hold_cell(holder, main_grid, (row, col));
            } else if let Some(row) = alt {
                // When: `alt` is a row, the line is on the alternate screen, where an image stays on its row.
                alternate.hold(holder, CellAnchor::after(Some(row), col), 0);
            }
        };
        let mut images = self.images.lock();
        // Out of the store meanwhile, so its list can change.
        let mut flight = std::mem::take(images.flight());
        let parsed_at: Vec<_> = images.iter().map(|image| flight.parsed_at(image)).collect();
        for (index, image) in images.iter().enumerate().filter(|(_, image)| image.draws_at_anchor())
        {
            let line = image.scroll_mark.saturating_add(u64::from(image.row));
            hold_line(Holder::Image(index), line, image.col);
        }
        for (index, cell) in flight.cells().enumerate() {
            hold_line(Holder::Flight(index), cell.2.saturating_add(u64::from(cell.0)), cell.1);
        }

        for cell in &mut alternate.cells {
            // All of its rows are clipped.
            let cut =
                |row| grid.row_at_abs(row).is_none_or(|line| cell.col >= line.cut_from(new_cols));
            cell.row = cell.row.filter(|row| cell.past_end || !cut(*row));
        }

        parser.resize_for(host, cols, rows, &mut primary.cells);

        let grid = parser.grid();
        primary.add_offsets();
        alternate.add_offsets();
        for cell in &mut alternate.cells {
            cell.row = cell.row.filter(|row| *row < u64::from(grid.rows));
        }
        let evicted_now = grid.scrollback_evicted();
        let gone = evicted_now - evicted;
        if let Some((edges, width)) = block {
            *self.selection =
                block_corners(&primary.cells[edges], width, grid, (gone, from_one_column))
                    .and_then(|(start, end)| valid?.moved(start, end, grid));
        }
        let bottom = grid.scrollback_len() + usize::from(grid.rows) - 1;
        let last = usize::from(grid.cols) - 1;
        let mut flight_cells: Vec<_> = flight.cells().collect();
        let mut lost_hints = Vec::new();
        let mut lost_image = false;
        // The ends of the selection and of copy mode's range, and whether a part of either was cut.
        let (mut selected, mut copied) = ([None; 2], [None; 2]);
        let (mut selection_cut, mut copy_cut) = (false, false);
        let main =
            Screen { first_line, lines_scrolled: grid.primary_screen().lines_scrolled(), gone };
        let covering =
            Screen { first_line: first_alt_line, lines_scrolled: grid.lines_scrolled(), gone: 0 };
        let moved = primary.holders.into_iter().zip(primary.cells).map(|held| (held, &main));
        let clipped =
            alternate.holders.into_iter().zip(alternate.cells).map(|held| (held, &covering));
        for ((holder, CellAnchor { row, col, .. }), screen) in moved.chain(clipped) {
            // The row as the grid counts it now. The selection, search and labels count the primary
            // screen's evicted rows themselves.
            let retained = row.map(|row| row.saturating_sub(screen.gone));
            let place = retained.map(|row| (usize::from(col).min(last), row as usize));
            let line = row.map(|row| screen.first_line + row);
            // Where an image goes. One whose cell is gone keeps the place it had, on no screen.
            let anchor = |(row, old_col, _)| {
                line.map_or((row, old_col, NOWHERE), |line| {
                    anchor_at((line, col), screen.lines_scrolled)
                })
            };
            match holder {
                Holder::BlockEdge => {
                    // When: the holder is a `BlockEdge`, block_corners has read all of them above.
                }
                Holder::ViewTop => {
                    // The view starts in history, of which no row is cut.
                    if let Some(row) = retained {
                        viewport.move_primary_row(view_field, row, grid);
                    }
                }
                Holder::SelectionFirst => selected[0] = row.map(|row| (row, col)),
                Holder::SelectionLast => selected[1] = row.map(|row| (row, col)),
                Holder::CopyFirst | Holder::CopyLast => {
                    // A range ends when its first row leaves history.
                    let end = row.and_then(|row| row.checked_sub(screen.gone));
                    copied[usize::from(matches!(holder, Holder::CopyLast))] =
                        end.map(|row| (row, col));
                }
                Holder::RangeText(Range { in_copy_mode, continues }) => {
                    let whole =
                        retained.is_some_and(|row| text_is_whole(grid, (row, col), continues));
                    let cut = if in_copy_mode { &mut copy_cut } else { &mut selection_cut };
                    *cut |= !whole;
                }
                Holder::DragStart => {
                    if let Some(row) = retained {
                        *self.select_anchor = (row, col);
                    }
                }
                Holder::SearchFocus => {
                    if let Some((search, row)) = self.search.as_deref_mut().zip(row) {
                        search.keep_focus_at((row, col), evicted);
                    }
                }
                Holder::Image(index) => {
                    let (image, old) = (&images[index], images[index].scroll_mark);
                    let stays = line == Some(old.saturating_add(u64::from(image.row)));
                    lost_image |= line.is_none();
                    if !stays || image.col != col {
                        // Only an image that moved or is gone edits the list, which a frame may share.
                        let image = &mut images[index];
                        (image.row, image.col, image.scroll_mark) =
                            anchor((image.row, image.col, image.scroll_mark));
                    }
                }
                Holder::Flight(index) => *flight_cells[index] = anchor(*flight_cells[index]),
                Holder::CopyCursor | Holder::Hint(..) => {
                    // When: the holder is a `CopyCursor` or a label, copy mode owns it.
                    let Some(mode) = self.copy_mode.as_mut() else {
                        // When: copy_mode is absent, no such holder was collected.
                        continue;
                    };
                    match (holder, &mut mode.quick_select) {
                        (Holder::CopyCursor, _) => {
                            mode.cursor = place.unwrap_or((usize::from(col).min(last), bottom));
                        }
                        (Holder::Hint(index, was_shown), Some(state)) => {
                            // When: the holder is a `Hint`, its label moves with its text or goes with it.
                            let hint = &mut state.hints[index];
                            let end = place
                                .and_then(|(_, now)| hint.shown_through(grid, now, col.into()));
                            let Some(row) = row.filter(|_| {
                                usize::from(col) <= last && (end.is_some() || !was_shown)
                            }) else {
                                // When: the row or a part of the text that `was_shown` is cut, the label goes.
                                lost_hints.push(index);
                                continue;
                            };
                            let width = end.map_or(hint.col_end - hint.col_start, |end| {
                                end - usize::from(col)
                            });
                            let counted = evicted_now - screen.gone - state.scrollback_evicted;
                            hint.row = (row + counted) as usize;
                            hint.col_start = usize::from(col);
                            hint.col_end = (hint.col_start + width).min(last);
                        }
                        _ => {
                            // When: the holder is a `Hint` and `quick_select` is gone, no label is left.
                        }
                    }
                }
            }
        }
        if let Some(range) = valid.filter(|range| !range.block) {
            // A range that covered no text can end before it starts, with none to select.
            *self.selection = moved_ends(selected).and_then(|(first, last)| {
                let last = (last.0, last.1 + second_half(grid, last, gone, from_one_column));
                let (mut start, mut end) = (first, last);
                if range.start > range.end {
                    // It was dragged up or to the left.
                    std::mem::swap(&mut start, &mut end);
                }
                range.moved(start, end, grid)
            });
        }
        if selection_cut {
            *self.selection = None;
        }
        if let Some(mode) = self.copy_mode.as_mut().filter(|mode| mode.anchor.is_some()) {
            // Its range goes on with both ends or not at all.
            let ends = moved_ends(copied).filter(|_| !copy_cut).map(|(first, last)| {
                let last = (last.0, last.1 + second_half(grid, last, 0, one_column));
                [first, last].map(|(row, col)| (usize::from(col), row as usize))
            });
            // The cursor must be in view. On its row, a range that starts out of view would then take in the
            // text before that place.
            let in_view = |[first, end]: &[(usize, usize); 2]| {
                first.0 <= last || (!cursor_is_first && first.1 < end.1)
            };
            let ends = ends.filter(in_view);
            mode.anchor = ends.map(|[first, end]| if cursor_is_first { end } else { first });
            if let Some([first, end]) = ends {
                let (col, row) = if cursor_is_first { first } else { end };
                mode.cursor = (col.min(last), row);
            } else {
                // When: `ends` is None, a part of the range is gone, and the cursor is left alone.
                mode.mode = CopyMode::Cursor;
            }
        }
        if let Some(state) = self.copy_mode.as_mut().and_then(|mode| mode.quick_select.as_mut()) {
            for &index in lost_hints.iter().rev() {
                state.hints.remove(index);
            }
            if state.hints.is_empty() && !lost_hints.is_empty() {
                *self.copy_mode = None;
            }
        }
        flight.note_resize(images.iter().map(key_of).zip(parsed_at));
        let in_flight = flight.in_flight();
        *images.flight() = flight;
        if lost_image && !in_flight {
            // A cell that was cut takes its images along. While the worker is not done, an erase may still
            // free their data, so it takes them. Pixels are freed after the store is let go.
            let mut removed = take_unplaced(&mut images);
            removed.extend(trim_inline_images_charged(&mut images, self.image_charge));
            drop(images);
            drop(removed);
        }
        valid.is_some()
    }
}

#[cfg(test)]
#[path = "resize_anchors_tests.rs"]
mod resize_anchors_tests;
