//! What a window holds by row and column in one pane, moved with its text when the pane is resized.
//!
//! The selection, a view scrolled into history, the focused search match, copy mode and anchored
//! images name cells of the primary screen. A resize wraps its lines again, so each of them goes to
//! the grid as a [`CellAnchor`] before the change and is read back after it, under one parser lock.

use sonicterm_grid::grid::{bounded_grid_size, CellAnchor, ResizeHost};
use sonicterm_ui::copy_mode::CopyModeState;
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::{revalidate_selection, Selection};
use sonicterm_vt::vt::Parser;

use super::media::InlineImageStore;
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
    /// Copy mode, if it is on this pane.
    pub(super) copy_mode: Option<&'window mut CopyModeState>,
    pub(super) images: &'window InlineImageStore,
}

/// Which holder an anchor belongs to.
enum Holder {
    ViewTop,
    SelectionStart(Selection),
    SelectionEnd,
    DragStart,
    SearchFocus,
    CopyCursor,
    CopyAnchor,
    /// A quick-select label, by index. The highlight behind it stays on the label's row.
    Hint(usize),
    Image(usize),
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
        let mut holders = Vec::new();
        let mut cells = Vec::new();
        let mut hold = |holder, row: u64, col: u16| {
            holders.push(holder);
            cells.push(CellAnchor::cell(row, col));
        };
        let (viewport, view_field) = self.viewport;
        viewport.reconcile(view_field, super::viewport_anchor::ViewportBaseline::of(grid));
        if let Some(row) = viewport.primary_row(evicted) {
            hold(Holder::ViewTop, row, 0);
        }
        let valid =
            self.selection.filter(|selection| !selection.on_alt_screen).and_then(|mut range| {
                (!revalidate_selection(&mut range, self.pane_id, grid)).then_some(range)
            });
        if let Some(range) = valid {
            hold(Holder::SelectionStart(range), range.start.0, range.start.1);
            hold(Holder::SelectionEnd, range.end.0, range.end.1);
            if range.contains(self.select_anchor.0, self.select_anchor.1) {
                hold(Holder::DragStart, self.select_anchor.0, self.select_anchor.1);
            }
        }
        if let Some((row, col)) = self.search.as_ref().and_then(|search| search.focus_cell(grid)) {
            hold(Holder::SearchFocus, row, col);
        }
        if let Some(mode) = self.copy_mode.as_ref().filter(|_| !grid.is_alt()) {
            let mut hold = |holder, (col, row): (usize, usize)| {
                hold(holder, row as u64, u16::try_from(col).unwrap_or(u16::MAX));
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
        // Only a new width moves an image away from the row its text scrolls to.
        let mut images =
            (cols != grid.cols && self.images.has_images()).then(|| self.images.lock());
        let first_line = grid.primary_screen().row_token(0).line;
        for (index, image) in images.iter().flat_map(|images| images.iter().enumerate()) {
            let line = image.scroll_mark.saturating_add(u64::from(image.row));
            if let Some(row) = line.checked_sub(first_line).filter(|_| image.draws_at_anchor()) {
                hold(Holder::Image(index), row, image.col);
            }
        }

        parser.resize_for(HOST, cols, rows, &mut cells);

        let grid = parser.grid();
        let primary = grid.primary_screen();
        let gone = grid.scrollback_evicted() - evicted;
        let mut range = None;
        for (holder, CellAnchor { row, col, .. }) in holders.into_iter().zip(cells) {
            let Some(row) = row else {
                // When: `row` is None, the cell was cut off below the screen. A range ends with it.
                if matches!(holder, Holder::SelectionStart(_) | Holder::SelectionEnd) {
                    (range, *self.selection) = (None, None);
                }
                continue;
            };
            // The row as the grid counts it now; the selection, search and hints subtract `gone` later.
            let retained = row.saturating_sub(gone);
            let place = (usize::from(col), retained as usize);
            match holder {
                Holder::ViewTop => viewport.move_primary_row(view_field, retained, grid),
                Holder::SelectionStart(old) => range = Some((old, (row, col))),
                Holder::SelectionEnd => {
                    *self.selection =
                        range.and_then(|(old, start)| old.moved(start, (row, col), grid));
                }
                Holder::DragStart => *self.select_anchor = (retained, col),
                Holder::SearchFocus => {
                    if let Some(search) = &mut self.search {
                        search.keep_focus_at((row, col), evicted);
                    }
                }
                Holder::Image(index) => {
                    // When: an `Image` moved, its mark is where its new row is the screen's first.
                    let Some(image) = images.as_mut().and_then(|images| images.get_mut(index))
                    else {
                        // When: the locked list has no such image, nothing is anchored there.
                        continue;
                    };
                    let line = first_line + row;
                    image.scroll_mark = line.min(primary.lines_scrolled());
                    image.row = (line - image.scroll_mark) as u16;
                    image.col = col;
                }
                Holder::CopyCursor | Holder::CopyAnchor | Holder::Hint(..) => {
                    // When: the holder is a `CopyCursor`, an anchor or a label, copy mode owns it.
                    let Some(mode) = &mut self.copy_mode else {
                        // When: copy_mode is absent, no such holder was collected.
                        continue;
                    };
                    match (holder, &mut mode.quick_select) {
                        (Holder::CopyCursor, _) => mode.cursor = place,
                        (Holder::CopyAnchor, _) => mode.anchor = Some(place),
                        (Holder::Hint(index), Some(state)) => {
                            let hint = &mut state.hints[index];
                            let width = hint.col_end - hint.col_start;
                            let last = usize::from(grid.cols) - 1;
                            hint.row = (row + (evicted - state.scrollback_evicted)) as usize;
                            hint.col_start = place.0;
                            hint.col_end = (place.0 + width).min(last);
                        }
                        _ => {
                            // When: the holder is a `Hint` and `quick_select` is gone, no label is left.
                        }
                    }
                }
            }
        }
        valid.is_some()
    }
}

#[cfg(test)]
#[path = "resize_anchors_tests.rs"]
mod resize_anchors_tests;
