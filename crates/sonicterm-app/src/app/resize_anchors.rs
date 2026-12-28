//! What a window holds by row and column in one pane, moved with its text when the pane is resized.
//!
//! The selection, a view scrolled into history, the focused search match, copy mode, anchored images
//! and the images and erases the VT worker has yet to apply name cells of the primary screen. A resize
//! wraps its lines again, so each of them goes to the grid as a [`CellAnchor`] before the change and is
//! read back after it, under one parser lock. The alternate screen is clipped, so a cell there only
//! stays or goes. What names a row that was cut goes with it.

use sonicterm_grid::grid::{bounded_grid_size, CellAnchor, ResizeHost};
use sonicterm_ui::copy_mode::{CopyMode, CopyModeState};
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::{revalidate_selection, Selection};
use sonicterm_vt::vt::Parser;

use super::media::{
    anchor_at, take_unplaced, trim_inline_images_charged, InlineImageStore,
    SharedInlineMediaCharge, NOWHERE,
};
use super::viewport_anchor::ViewportAnchor;

/// Every pane on Windows runs in a pseudoconsole.
const HOST: ResizeHost = if cfg!(windows) { ResizeHost::Console } else { ResizeHost::Pty };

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
    SelectionStart(Selection),
    SelectionEnd,
    /// The first or last cell of one row of a block selection.
    BlockEdge,
    DragStart,
    SearchFocus,
    CopyCursor,
    CopyAnchor,
    /// A quick-select label, by index. The highlight behind it stays on the label's row.
    Hint(usize),
    Image(usize),
    /// A cell the VT worker holds, by its place among them.
    Flight(usize),
}

/// The holders and their cells on one screen, in the same order.
#[derive(Default)]
struct Held {
    holders: Vec<Holder>,
    cells: Vec<CellAnchor>,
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
    fn hold(&mut self, holder: Holder, row: u64, col: u16) {
        self.holders.push(holder);
        self.cells.push(CellAnchor::cell(row, col));
    }
}

/// The corners of a block selection after its row `edges` moved: `None` unless every row's part of
/// `width` columns is on a row of its own, all below each other in the same columns.
fn block_corners(edges: &[CellAnchor], width: u16) -> Option<((u64, u16), (u64, u16))> {
    let rows = edges.as_chunks::<2>().0;
    let ([first, end], [last, _]) = (rows.first()?, rows.last()?);
    let (top, left, right) = (first.row?, first.col, end.col);
    let whole = right.checked_sub(left)? + 1 == width
        && rows.iter().zip(top..).all(|([from, to], row)| {
            (from.row, to.row) == (Some(row), Some(row)) && (from.col, to.col) == (left, right)
        });
    whole.then_some(((top, left), (last.row?, right)))
}

impl CellHolders<'_> {
    /// Resize the grid of `parser` and move every holder. Returns whether the selection changed.
    pub(super) fn resize(mut self, parser: &mut Parser, cols: u16, rows: u16) -> bool {
        let grid = parser.grid();
        if (grid.cols, grid.rows) == bounded_grid_size(cols.into(), rows.into()) {
            // When: `cols` and `rows` are the grid's own, no cell moves.
            return false;
        }
        let evicted = grid.scrollback_evicted();
        // The primary screen's cells move with their text. The alternate screen is only clipped.
        let (mut primary, mut alternate) = (Held::default(), Held::default());
        let (viewport, view_field) = self.viewport;
        viewport.reconcile(view_field, super::viewport_anchor::ViewportBaseline::of(grid));
        if let Some(row) = viewport.primary_row(evicted) {
            primary.hold(Holder::ViewTop, row, 0);
        }
        let valid =
            self.selection.filter(|selection| !selection.on_alt_screen).and_then(|mut range| {
                (!revalidate_selection(&mut range, self.pane_id, grid)).then_some(range)
            });
        let mut block = None;
        if let Some(range) = valid {
            if range.block {
                let (start, end) = range.normalized();
                let first = primary.cells.len();
                for row in start.0..=end.0 {
                    primary.hold(Holder::BlockEdge, row, start.1);
                    primary.hold(Holder::BlockEdge, row, end.1);
                }
                block = Some((first..primary.cells.len(), end.1 - start.1 + 1));
            } else {
                // When: `block` is clear, the text between the two ends moves with them.
                primary.hold(Holder::SelectionStart(range), range.start.0, range.start.1);
                primary.hold(Holder::SelectionEnd, range.end.0, range.end.1);
            }
            if range.contains(self.select_anchor.0, self.select_anchor.1) {
                primary.hold(Holder::DragStart, self.select_anchor.0, self.select_anchor.1);
            }
        }
        if let Some((row, col)) = self.search.as_ref().and_then(|search| search.focus_cell(grid)) {
            primary.hold(Holder::SearchFocus, row, col);
        }
        if let Some(mode) = self.copy_mode.as_ref() {
            let held = if grid.is_alt() { &mut alternate } else { &mut primary };
            let mut hold = |holder, (col, row): (usize, usize)| {
                held.hold(holder, row as u64, u16::try_from(col).unwrap_or(u16::MAX));
            };
            hold(Holder::CopyCursor, mode.cursor);
            if let Some(anchor) = mode.anchor {
                hold(Holder::CopyAnchor, anchor);
            }
            if let Some(state) = &mode.quick_select {
                for (index, hint) in state.hints.iter().enumerate() {
                    if let Some(row) = state.hint_row_now(hint, evicted) {
                        hold(Holder::Hint(index), (hint.col_start, row));
                    }
                }
            }
        }
        // Images and the worker's cells name lines of either screen. One in neither, such as a line that
        // left history, does not move.
        let first_line = grid.primary_screen().row_token(0).line;
        let first_alt_line = grid.row_token(0).line;
        let (last_col, is_alt) = (grid.cols - 1, grid.is_alt());
        let screen_rows = u64::from(grid.rows);
        let primary_rows = grid.primary_screen().scrollback_len() as u64 + screen_rows;
        let mut hold_line = |holder, line: u64, col: u16| {
            let row = line.checked_sub(first_line).filter(|row| *row < primary_rows);
            let alt = line.checked_sub(first_alt_line).filter(|row| is_alt && *row < screen_rows);
            if let Some(row) = row {
                primary.hold(holder, row, col.min(last_col));
            } else if let Some(row) = alt {
                // When: `alt` is a row, the line is on the alternate screen.
                alternate.hold(holder, row, col);
            }
        };
        let mut images = self.images.lock();
        for (index, image) in images.iter().enumerate().filter(|(_, image)| image.draws_at_anchor())
        {
            let line = image.scroll_mark.saturating_add(u64::from(image.row));
            hold_line(Holder::Image(index), line, image.col);
        }
        for (index, anchor) in images.flight().anchors().enumerate() {
            let line = anchor.2.saturating_add(u64::from(anchor.0));
            hold_line(Holder::Flight(index), line, anchor.1);
        }

        parser.resize_for(HOST, cols, rows, &mut primary.cells);

        let grid = parser.grid();
        for cell in &mut alternate.cells {
            cell.row = cell.row.filter(|row| *row < u64::from(grid.rows));
        }
        if let Some((edges, width)) = block {
            *self.selection = block_corners(&primary.cells[edges], width)
                .and_then(|(start, end)| valid?.moved(start, end, grid));
        }
        let evicted_now = grid.scrollback_evicted();
        let bottom = grid.scrollback_len() + usize::from(grid.rows) - 1;
        let last = usize::from(grid.cols) - 1;
        let mut flight = vec![None; images.flight().anchors().count()];
        let mut lost_hints = Vec::new();
        let mut lost_image = false;
        let mut range = None;
        let main = Screen {
            first_line,
            lines_scrolled: grid.primary_screen().lines_scrolled(),
            gone: evicted_now - evicted,
        };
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
            let anchor = line.map_or(NOWHERE, |line| anchor_at((line, col), screen.lines_scrolled));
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
                Holder::SelectionStart(old) => range = row.map(|row| (old, (row, col))),
                Holder::SelectionEnd => {
                    // A range ends with either of its rows.
                    *self.selection = range
                        .zip(row)
                        .and_then(|((old, start), row)| old.moved(start, (row, col), grid));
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
                        (image.row, image.col, image.scroll_mark) = anchor;
                    }
                }
                Holder::Flight(index) => flight[index] = Some(anchor),
                Holder::CopyCursor | Holder::CopyAnchor | Holder::Hint(..) => {
                    // When: the holder is a `CopyCursor`, an anchor or a label, copy mode owns it.
                    let Some(mode) = self.copy_mode.as_mut() else {
                        // When: copy_mode is absent, no such holder was collected.
                        continue;
                    };
                    match (holder, &mut mode.quick_select) {
                        (Holder::CopyCursor, _) => {
                            mode.cursor = place.unwrap_or((usize::from(col).min(last), bottom));
                        }
                        (Holder::CopyAnchor, _) => {
                            // A range in copy mode ends with its row.
                            mode.anchor = place;
                            if place.is_none() {
                                mode.mode = CopyMode::Cursor;
                            }
                        }
                        (Holder::Hint(index), Some(state)) => {
                            // When: the holder is a `Hint`, its label moves with its text or goes with it.
                            let Some(row) = row.filter(|_| usize::from(col) <= last) else {
                                // When: `row` is None or the column is past `last`, the label's text was cut.
                                lost_hints.push(index);
                                continue;
                            };
                            let hint = &mut state.hints[index];
                            let width = hint.col_end - hint.col_start;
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
        if let Some(state) = self.copy_mode.as_mut().and_then(|mode| mode.quick_select.as_mut()) {
            for &index in lost_hints.iter().rev() {
                state.hints.remove(index);
            }
            if state.hints.is_empty() && !lost_hints.is_empty() {
                *self.copy_mode = None;
            }
        }
        for (named, moved) in images.flight().anchors().zip(flight) {
            if let Some((row, col, mark)) = moved {
                // The end of a row stays its end at any width.
                *named = (row, if named.1 == u16::MAX { u16::MAX } else { col }, mark);
            }
        }
        images.flight().note_resize(grid.cols - 1);
        if lost_image {
            // A row that was cut takes its images along. Pixels are freed after the store is let go.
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
