//! Grid selection model.
//!
//! Coordinates are grid cells, not pixels. The ROW is a scrollback-ABSOLUTE
//! index (0 = oldest scrollback row; `scrollback_len()` = first live row) so
//! a selection tracks the same TEXT as the viewport scrolls. The COLUMN is a
//! plain cell column. The selection is anchored at `start` and extends to
//! `end`; the pair may be in any order. The app layer converts the
//! viewport-relative row returned by `pixel_to_pane_cell` to an absolute row
//! by adding the viewport's top absolute row before building or extending a
//! `Selection`, and the renderer maps the absolute row back to a viewport row
//! for drawing.

use std::hash::{Hash, Hasher};

use sonicterm_grid::grid::{CellFlags, Grid, Row};

/// The granularity a drag extends at, set on press by the click count.
///
/// WezTerm calls this the `SelectionMode`. After a double-click (word) or
/// triple-click (line), dragging extends the selection BY WHOLE WORDS /
/// WHOLE LINES around the original anchor cell, rather than cell-by-cell.
/// A single click is `Cell` and keeps the exact-cell extend behavior.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SelectMode {
    /// Single-click: drag extends to the exact cell under the cursor.
    #[default]
    Cell,
    /// Double-click: drag extends by whole words, keeping the anchor word.
    Word,
    /// Triple-click: drag extends by whole rows, keeping the anchor row.
    Line,
    /// Alt-press: drag selects the same columns of every row between the anchor and the cursor.
    Block,
}

/// Exact copied-text identity bound to one screen-buffer incarnation.
///
/// Covers the selected cells and the automatic-wrap marks on the selected rows
/// after the first, because those marks decide the copied separators and trimming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionContentFingerprint {
    screen_epoch: u64,
    content: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub start: (u64, u16), // (abs_row, col)
    pub end: (u64, u16),
    /// The endpoints are opposite corners of a rectangle: every selected row covers the columns
    /// between them, instead of the text running from one endpoint to the other.
    pub block: bool,
    /// Distinguishes a deliberate region from a bare point anchor.
    ///
    /// `false` = a point/click anchor (single-click): it is "empty" while
    /// `start == end` and clears on mouse release. `true` = a deliberate
    /// word/line/region selection (double/triple-click): it is NEVER treated
    /// as empty, even when it covers a single cell, so a one-character word
    /// or an empty line stays visible, copyable, and survives release.
    pub anchored: bool,
    /// Pane whose content sequence `content_seq` belongs to.
    ///
    /// SonicTerm stores selection state per window while row sequences are
    /// per pane. Keeping the identity beside the sequence prevents a pane-focus
    /// change from comparing unrelated counters and invalidating arbitrarily.
    pub pane_id: Option<u64>,
    /// Grid cell-content sequence observed when this selection was last created
    /// or extended. Mirrors WezTerm's selection seqno: rows changed after this
    /// value may invalidate the selected range; older dirty state cannot.
    pub content_seq: u64,
    /// Screen buffer the selected content came from. Switching between primary
    /// and alternate screens replaces every row's identity, so a selection from
    /// the previous buffer cannot remain copyable on the next one.
    pub on_alt_screen: bool,
    /// Number of oldest scrollback rows already removed when the endpoints were
    /// recorded. A later eviction rebases surviving absolute rows by the delta.
    pub scrollback_evicted: u64,
    /// Hash of the exact selected cell range at the latest creation/extension.
    ///
    /// `None` keeps legacy/headless constructors usable. Production mouse paths
    /// bind this from the live grid so same-value repaints survive while any
    /// character, style, hyperlink, wide-cell, or combining change invalidates.
    /// A changed automatic-wrap mark inside the range also invalidates, because
    /// it changes the copied line breaks even when every cell is unchanged.
    pub content_fingerprint: Option<SelectionContentFingerprint>,
}

impl Selection {
    /// Point anchor at `(row, col)`: an unanchored, empty selection that a
    /// subsequent drag extends.
    pub fn new(row: u64, col: u16) -> Self {
        Self {
            start: (row, col),
            end: (row, col),
            block: false,
            anchored: false,
            pane_id: None,
            content_seq: 0,
            on_alt_screen: false,
            scrollback_evicted: 0,
            content_fingerprint: None,
        }
    }

    /// Bind this selection to the pane and grid state it was created from.
    #[must_use]
    pub fn with_content_state(
        mut self,
        pane_id: u64,
        content_seq: u64,
        on_alt_screen: bool,
        scrollback_evicted: u64,
    ) -> Self {
        self.pane_id = Some(pane_id);
        self.content_seq = content_seq;
        self.on_alt_screen = on_alt_screen;
        self.scrollback_evicted = scrollback_evicted;
        self
    }

    /// Bind the exact selected-cell fingerprint from `grid` to this selection.
    #[must_use]
    pub fn with_content_fingerprint(mut self, grid: &Grid) -> Self {
        self.content_fingerprint = selection_content_fingerprint(&self, grid);
        self
    }

    /// Extend the range and advance its content baseline, matching WezTerm's
    /// `extend_selection_at_mouse_cursor` behavior.
    pub fn extend_with_content_state(
        &mut self,
        row: u64,
        col: u16,
        pane_id: u64,
        content_seq: u64,
        on_alt_screen: bool,
        scrollback_evicted: u64,
    ) {
        self.end = (row, col);
        self.pane_id = Some(pane_id);
        self.content_seq = content_seq;
        self.on_alt_screen = on_alt_screen;
        self.scrollback_evicted = scrollback_evicted;
    }

    /// Move the free end of the selection to `(row, col)`, leaving the anchor
    /// and the recorded content baseline untouched.
    pub fn extend(&mut self, row: u64, col: u16) {
        self.end = (row, col);
    }

    /// Return the normalized (top-left, bottom-right) pair; a block's columns are ordered apart
    /// from its rows.
    pub fn normalized(&self) -> ((u64, u16), (u64, u16)) {
        if self.block {
            // When: `block` is set, any two opposite corners name one rectangle.
            let (start, end) = (self.start, self.end);
            return (
                (start.0.min(end.0), start.1.min(end.1)),
                (start.0.max(end.0), start.1.max(end.1)),
            );
        }
        let (mut start, mut end) = (self.start, self.end);
        if (start.0, start.1) > (end.0, end.1) {
            std::mem::swap(&mut start, &mut end);
        }
        (start, end)
    }

    /// True when (abs_row, col) is inside the selection (inclusive).
    pub fn contains(&self, row: u64, col: u16) -> bool {
        let (start, end) = self.normalized();
        let point = (row, col);
        // A block's rows are bounded by the point order too, so only its columns need their own check.
        point >= start && point <= end && (!self.block || (start.1..=end.1).contains(&col))
    }

    /// Empty selection — a bare point anchor (`start == end`) that was not
    /// deliberately anchored. An anchored word/line selection is never empty,
    /// even when it covers a single cell, so callers that treat `is_empty()`
    /// as "no selection" (release-clear, copy, highlight draw) keep a
    /// single-character word or empty-line selection alive.
    pub fn is_empty(&self) -> bool {
        self.start == self.end && !self.anchored
    }

    /// Select the word under `(abs_row, col)` — the double-click behavior.
    /// `abs_row` is a scrollback-ABSOLUTE row; the matching `Row` is read via
    /// [`Grid::row_at_abs`] so word boundaries come from the correct line
    /// whether the viewport is scrolled or not.
    ///
    /// A "word" is the maximal run of word characters (see
    /// [`is_word_char`]) around the clicked column on the same row. Wide
    /// glyphs are treated as a single unit: the trailing `WIDE_CONT` cell
    /// resolves to its lead cell's character, a click on either half
    /// expands from the lead column, and the span always holds both halves.
    /// If the clicked glyph is itself a boundary (whitespace / non-word
    /// punctuation), the selection is just that glyph — one cell, or both
    /// halves of a wide one. It does not expand across whitespace.
    pub fn word_at(grid: &Grid, row: u64, col: u16) -> Selection {
        let Some(line) = grid.row_at_abs(row) else {
            // When: row_at_abs resolves no line at that absolute row because it
            // fell out of scrollback; fall back to a bare point anchor.
            return Selection::new(row, col);
        };
        let len = line.len();
        if len == 0 {
            // When: len is zero, so the row holds no cells to scan for word
            // boundaries; anchor on the clicked cell instead.
            return Selection::new(row, col);
        }
        // Build a per-column char slice for the row. A WIDE_CONT cell (the
        // trailing half of a wide glyph) carries its lead cell's character
        // so the wide glyph reads as one contiguous word unit during the
        // boundary scan.
        let mut chars: Vec<char> = Vec::with_capacity(len);
        let mut last_lead = ' ';
        // A trailing half counts only right after its lead; an orphan is an ordinary blank cell.
        let is_trailing_half = |column: usize| {
            column > 0
                && column < len
                && line[column].flags.contains(CellFlags::WIDE_CONT)
                && line[column - 1].flags.contains(CellFlags::WIDE)
        };
        for column in 0..len {
            let cell = &line[column];
            if is_trailing_half(column) {
                chars.push(last_lead);
            } else {
                // When: is_trailing_half is false, cell carries its own glyph, so
                // record it as the lead that a following trailing half repeats.
                last_lead = cell.ch;
                chars.push(cell.ch);
            }
        }
        let clamped_col = (col as usize).min(len - 1);
        // Copying skips a trailing half, so a span holding only that half would copy nothing.
        let lead_col = clamped_col - usize::from(is_trailing_half(clamped_col));
        let (left, right) = word_bounds(&chars, lead_col);
        let right = right + usize::from(is_trailing_half(right + 1));
        Selection {
            start: (row, left as u16),
            end: (row, right as u16),
            block: false,
            anchored: true,
            pane_id: None,
            content_seq: grid.content_seq(),
            on_alt_screen: grid.is_alt(),
            scrollback_evicted: grid.scrollback_evicted(),
            content_fingerprint: None,
        }
        .with_content_fingerprint(grid)
    }

    /// Select the whole row under `abs_row` — the triple-click behavior.
    /// `abs_row` is a scrollback-ABSOLUTE row. Spans column 0 through the
    /// last column. `as_text` trims trailing whitespace on copy, so
    /// selecting the full width is fine.
    pub fn line_at(grid: &Grid, row: u64) -> Selection {
        let last_col = match grid.row_at_abs(row) {
            Some(line) => line.len().saturating_sub(1) as u16,
            None => grid.cols.saturating_sub(1),
        };
        Selection {
            start: (row, 0),
            end: (row, last_col),
            block: false,
            anchored: true,
            pane_id: None,
            content_seq: grid.content_seq(),
            on_alt_screen: grid.is_alt(),
            scrollback_evicted: grid.scrollback_evicted(),
            content_fingerprint: None,
        }
        .with_content_fingerprint(grid)
    }

    /// Word-mode drag (WezTerm `SelectionMode::Word`): the selection spans
    /// the union of the word at the `anchor` cell and the word at the
    /// `cursor` cell. Concretely, `word_at(anchor)` and `word_at(cursor)`
    /// are each resolved against the grid, then merged so the result's
    /// `start` is the earlier (row, col) corner and `end` the later one.
    ///
    /// Because the anchor word is always one of the two unioned spans, the
    /// selection NEVER shrinks below the originally double-clicked word —
    /// even when the cursor drags back onto the anchor (then the union is
    /// just the anchor word) or onto a word that is fully contained in it.
    /// Single-cell words and cross-row drags fall out of the (row, col)
    /// min/max naturally. Always `anchored = true`.
    pub fn word_drag(grid: &Grid, anchor: (u64, u16), cursor: (u64, u16)) -> Selection {
        let anchor_word = Selection::word_at(grid, anchor.0, anchor.1);
        let cursor_word = Selection::word_at(grid, cursor.0, cursor.1);
        // Each of anchor_word/cursor_word is already a single-row span with start <= end, but
        // the two may be on different rows or ordered either way, so merge
        // by (row, col) corner: the min of the two starts and the max of
        // the two ends.
        let start = anchor_word.start.min(cursor_word.start);
        let end = anchor_word.end.max(cursor_word.end);
        Selection {
            start,
            end,
            block: false,
            anchored: true,
            pane_id: None,
            content_seq: grid.content_seq(),
            on_alt_screen: grid.is_alt(),
            scrollback_evicted: grid.scrollback_evicted(),
            content_fingerprint: None,
        }
        .with_content_fingerprint(grid)
    }

    /// Line-mode drag (WezTerm `SelectionMode::Line`): the selection spans
    /// whole rows from `anchor_row` to `cursor_row` inclusive, in either
    /// drag direction. `start` is column 0 of the top row; `end` is the
    /// last column of the bottom row (so `as_text` yields full lines).
    /// The anchor row is always inside `min..=max`, so the selection never
    /// shrinks below the originally triple-clicked line. Always
    /// `anchored = true`.
    pub fn line_drag(grid: &Grid, anchor_row: u64, cursor_row: u64) -> Selection {
        let top = anchor_row.min(cursor_row);
        let bottom = anchor_row.max(cursor_row);
        let last_col = match grid.row_at_abs(bottom) {
            Some(line) => line.len().saturating_sub(1) as u16,
            None => grid.cols.saturating_sub(1),
        };
        Selection {
            start: (top, 0),
            end: (bottom, last_col),
            block: false,
            anchored: true,
            pane_id: None,
            content_seq: grid.content_seq(),
            on_alt_screen: grid.is_alt(),
            scrollback_evicted: grid.scrollback_evicted(),
            content_fingerprint: None,
        }
        .with_content_fingerprint(grid)
    }

    /// This selection after a resize of `grid` moved its ends to `start` and `end`, which count the rows
    /// evicted since [`Self::scrollback_evicted`] as still there. `None` once one of its rows is gone.
    /// Both ends can be on one cell afterwards, since a wide character is one cell in a grid of one column.
    /// It stays selected.
    #[must_use]
    pub fn moved(mut self, start: (u64, u16), end: (u64, u16), grid: &Grid) -> Option<Selection> {
        let evicted = grid.scrollback_evicted() - self.scrollback_evicted;
        self.anchored |= !self.is_empty();
        self.start = (start.0.checked_sub(evicted)?, start.1);
        self.end = (end.0.checked_sub(evicted)?, end.1);
        self.scrollback_evicted = grid.scrollback_evicted();
        self.content_seq = grid.content_seq();
        // The cells are the same on other rows, so what was bound to the old rows is bound again.
        Some(match self.content_fingerprint {
            Some(_) => self.with_content_fingerprint(grid),
            None => self,
        })
    }

    /// Serialize the covered cells from `grid`. Rows are scrollback-ABSOLUTE
    /// and read via [`Grid::row_at_abs`]; a row past the bottom of the
    /// available buffer (`None`) ends the walk.
    pub fn as_text(&self, grid: &Grid) -> String {
        if self.block {
            // When: `block` is set, each row gives its own columns and wraps join nothing.
            return self.block_text(grid);
        }
        let (start, end) = self.normalized();
        plain_text_from_grid_range(
            grid,
            (usize::from(start.1), start.0),
            (usize::from(end.1), end.0),
        )
    }
}

/// Serialize a cell range as clipboard-safe plain text.
///
/// Rows join without a separator when the later row carries the grid's
/// automatic-wrap mark, and the earlier row keeps its selected trailing cells,
/// so a wrapped command, path, or URL copies as one line with any space at the
/// wrap boundary intact. Every other row boundary is a hard break: it emits a
/// newline and trims the earlier row's trailing whitespace, as does the end of
/// the selection. A row without a proven mark counts as a hard break.
///
/// Terminal UIs commonly draw a detached box frame in the pane's final column.
/// A cross-row selection necessarily spans that column on every intermediate
/// row. Strip only a coherent multi-row right frame: vertical sides on every
/// preceding row followed by a lower-right corner, with only hard breaks between
/// the rows. Isolated or incomplete patterns remain literal text.
pub fn plain_text_from_grid_range(grid: &Grid, start: (usize, u64), end: (usize, u64)) -> String {
    let mut out = String::new();
    let _ = walk_grid_range(grid, start, end, usize::MAX, |piece| match piece {
        RangePiece::Break => out.push('\n'),
        RangePiece::Text(text) => out.push_str(text),
    });
    out
}

/// Row span above which [`selection_extent`] reports `capped` without reading
/// any row.
pub const SELECTION_EXTENT_MAX_ROWS: u64 = 50_000;

/// Cells one [`selection_extent`] walk may visit, blank cells included, before
/// it stops and reports `capped`.
pub const SELECTION_EXTENT_MAX_CELLS: usize = 200_000;

/// Size of what copying a cell range would put on the clipboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectionExtent {
    /// Exact row span of the normalized endpoints, known even when capped.
    pub rows: u64,
    /// Logical lines in the copied text; zero when `capped`.
    pub lines: u64,
    /// Unicode scalar values in the copied text, newlines included; zero when
    /// `capped`.
    pub chars: u64,
    /// The span or the walk exceeded its bound, so `lines` and `chars` are
    /// not claimed.
    pub capped: bool,
}

/// Count the lines and characters [`plain_text_from_grid_range`] would produce
/// for the same range, within [`SELECTION_EXTENT_MAX_ROWS`] and
/// [`SELECTION_EXTENT_MAX_CELLS`].
///
/// Both functions share one row walk, so the counts are the copied text's
/// length. A span over the row bound is answered by arithmetic before any row
/// is read; a walk that would visit more cells than the bound stops there.
pub fn selection_extent(grid: &Grid, start: (usize, u64), end: (usize, u64)) -> SelectionExtent {
    selection_extent_counted(grid, start, end).0
}

/// [`selection_extent`] and the cells its walk read, never more than
/// [`SELECTION_EXTENT_MAX_CELLS`]; 0 when the span was capped by arithmetic.
pub fn selection_extent_counted(
    grid: &Grid,
    start: (usize, u64),
    end: (usize, u64),
) -> (SelectionExtent, u64) {
    let (first, last) = if (start.1, start.0) <= (end.1, end.0) {
        (start, end)
    } else {
        // When: start is after end in reading order, the endpoints are swapped.
        (end, start)
    };
    let rows = last.1 - first.1 + 1;
    let capped = SelectionExtent { rows, lines: 0, chars: 0, capped: true };
    if rows > SELECTION_EXTENT_MAX_ROWS
        || span_cells(grid, first, last) > SELECTION_EXTENT_MAX_CELLS as u64
    {
        // When: rows or span_cells exceeds its bound, the extent is capped
        // before any row is read, including the right-frame pre-scan.
        return (capped, 0);
    }
    let mut lines = 1_u64;
    let mut chars = 0_u64;
    let walked =
        walk_grid_range(grid, start, end, SELECTION_EXTENT_MAX_CELLS, |piece| match piece {
            RangePiece::Break => {
                lines += 1;
                chars += 1;
            }
            RangePiece::Text(text) => chars += text.chars().count() as u64,
        });
    match walked {
        Ok(cells_read) => {
            (SelectionExtent { rows, lines, chars, capped: false }, cells_read as u64)
        }
        // The walk ran out of its cell budget, so the partial counts are dropped
        // rather than shown as exact.
        Err(cells_read) => (capped, cells_read as u64),
    }
}

/// Cells the normalized range `first..=last` covers at the grid's width, by
/// arithmetic: the first row's remainder, whole middle rows, the last row's
/// prefix.
fn span_cells(grid: &Grid, first: (usize, u64), last: (usize, u64)) -> u64 {
    let cols = u64::from(grid.cols);
    let start_col = (first.0 as u64).min(cols);
    let end_cells = (last.0 as u64).saturating_add(1).min(cols);
    if first.1 == last.1 {
        // When: first and last share a row, the span is one column range.
        return end_cells.saturating_sub(start_col);
    }
    let middle_rows = last.1 - first.1 - 1;
    (cols - start_col).saturating_add(middle_rows.saturating_mul(cols)).saturating_add(end_cells)
}

/// One step of [`walk_grid_range`]'s output.
enum RangePiece<'text> {
    /// A hard break between two logical lines.
    Break,
    /// A row's selected text, already trimmed where the copy trims it.
    Text(&'text str),
}

/// The row walk shared by [`plain_text_from_grid_range`] and
/// [`selection_extent`]. Returns the cells read, as `Err` when visiting the
/// next row's cells would exceed `cell_budget`; the pieces emitted so far are
/// then incomplete.
fn walk_grid_range(
    grid: &Grid,
    mut start: (usize, u64),
    mut end: (usize, u64),
    cell_budget: usize,
    mut emit: impl FnMut(RangePiece<'_>),
) -> Result<usize, usize> {
    if (start.1, start.0) > (end.1, end.0) {
        std::mem::swap(&mut start, &mut end);
    }
    let ((start_col, start_row), (end_col, end_row)) = (start, end);
    let strip_right_frame = has_coherent_right_frame(grid, start_col, start_row, end_row);
    let mut cells_visited = 0_usize;
    let mut line = String::new();
    for row_idx in start_row..=end_row {
        let Some(row) = grid.row_at_abs(row_idx) else {
            // When: row_at_abs runs past the last buffered row; stop
            // serializing rather than emitting blank lines.
            break;
        };
        // A row without the automatic-wrap mark starts a new logical line.
        if row_idx != start_row && !row.soft_wrapped_from_previous() {
            emit(RangePiece::Break);
        }
        // A selected row keeps its trailing cells only when the next selected
        // row continues it; the final row and hard breaks trim padding.
        let below = (row_idx < end_row).then(|| grid.row_at_abs(row_idx + 1)).flatten();
        let continues = below.is_some_and(Row::soft_wrapped_from_previous);
        let col_start = if row_idx == start_row { start_col } else { 0 }.min(row.len());
        let requested_end = if row_idx == end_row {
            end_col.saturating_add(1)
        } else {
            // When: row_idx is an intermediate row inside the span, so the
            // whole row belongs to the selection, without a column left blank by a wrap.
            row.line_columns(below)
        };
        let requested_end = requested_end.min(row.len());
        let col_end = if strip_right_frame {
            detached_right_frame(row, col_start, requested_end)
                .map_or(requested_end, |(content_end, _)| content_end)
        } else {
            // When: strip_right_frame found no coherent multi-row border, so
            // copy the requested width verbatim.
            requested_end
        };
        let row_cells = cells_visited.saturating_add(col_end.saturating_sub(col_start));
        if row_cells > cell_budget {
            // When: row_cells passes cell_budget, the walk stops before reading
            // this row's cells.
            return Err(cells_visited);
        }
        cells_visited = row_cells;
        line.clear();
        for cell in row.get_range(col_start, col_end) {
            if cell.flags.contains(CellFlags::WIDE_CONT) {
                // When: cell is the trailing half of a wide glyph; its lead
                // cell already contributed the character.
                continue;
            }
            line.push(cell.ch);
            if let Some(extras) = cell.extras() {
                line.push_str(extras);
            }
        }
        if continues {
            // The next row soft-wraps from this one, so its trailing cells are
            // logical-line text and a space at the wrap boundary survives.
            emit(RangePiece::Text(&line));
        } else {
            // When: `continues` is false, a hard break or the selection end
            // follows, so trailing padding is trimmed.
            emit(RangePiece::Text(line.trim_end()));
        }
    }
    Ok(cells_visited)
}

fn has_coherent_right_frame(grid: &Grid, start_col: usize, start_row: u64, end_row: u64) -> bool {
    if start_row >= end_row {
        // When: start_row and end_row coincide, so there is no multi-row
        // border for a single-row selection to strip.
        return false;
    }
    let mut saw_vertical_side = false;
    for row_idx in start_row..=end_row {
        let Some(row) = grid.row_at_abs(row_idx) else {
            // When: row_at_abs cannot read a row in the span, so the border
            // cannot be confirmed and the text is copied unchanged.
            return false;
        };
        if row_idx != start_row && row.soft_wrapped_from_previous() {
            // When: a selected row continues its predecessor by automatic
            // wrapping, the final column holds wrapped text, not a TUI frame.
            return false;
        }
        let col_start = if row_idx == start_row { start_col } else { 0 }.min(row.len());
        let Some((_, frame)) = detached_right_frame(row, col_start, row.len()) else {
            // When: detached_right_frame isolates no glyph on this row, so the
            // candidate border is not coherent across the span.
            return false;
        };
        if row_idx == end_row {
            // When: row_idx reaches end_row, the border is complete only if
            // vertical sides preceded this closing corner.
            return saw_vertical_side && is_lower_right_frame_corner(frame);
        }
        if !is_vertical_frame_side(frame) {
            // When: is_vertical_frame_side rejects this glyph, the column holds
            // content rather than a border, so nothing is stripped.
            return false;
        }
        saw_vertical_side = true;
    }
    false
}

fn detached_right_frame(row: &Row, col_start: usize, col_end: usize) -> Option<(usize, char)> {
    if col_end != row.len() || col_end <= col_start {
        // When: col_end stops short of the row width or spans nothing, so no
        // right-edge glyph can be examined.
        return None;
    }
    let mut last_non_space = col_end;
    while last_non_space > col_start && row[last_non_space - 1].ch.is_whitespace() {
        last_non_space -= 1;
    }
    if last_non_space == col_start {
        // When: last_non_space rewinds to col_start, the span is blank and has
        // no trailing glyph to classify.
        return None;
    }
    let frame_col = last_non_space - 1;
    let frame = row[frame_col].ch;
    let at_right_edge = frame_col.saturating_add(2) >= row.len();
    let detached = frame_col > col_start
        && !row[frame_col - 1].flags.contains(CellFlags::WIDE_CONT)
        && row[frame_col - 1].ch.is_whitespace();
    if !at_right_edge || !detached {
        // When: at_right_edge or detached fails, the glyph sits inside ordinary
        // text rather than standing alone at the pane border.
        return None;
    }
    let mut content_end = frame_col;
    while content_end > col_start && row[content_end - 1].ch.is_whitespace() {
        content_end -= 1;
    }
    Some((content_end, frame))
}

fn is_vertical_frame_side(character: char) -> bool {
    matches!(character, '│' | '┃' | '┆' | '┇' | '┊' | '┋' | '╎' | '╏' | '║')
}

fn is_lower_right_frame_corner(character: char) -> bool {
    matches!(character, '┘' | '┙' | '┚' | '┛' | '╛' | '╜' | '╝' | '╯')
}

fn selection_content_fingerprint(
    selection: &Selection,
    grid: &Grid,
) -> Option<SelectionContentFingerprint> {
    let ((first_row, first_col), (last_row, last_col)) = selection.normalized();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (selection.block, last_row.saturating_sub(first_row), first_col, last_col).hash(&mut hasher);
    for row_index in first_row..=last_row {
        let row = grid.row_at_abs(row_index)?;
        if selection.block {
            // When: `block` is set, only the block's own cells are copied and no wrap mark counts.
            let columns = block_columns(row, first_col, last_col);
            columns.hash(&mut hasher);
            for cell in row.get_range(columns.start, columns.end) {
                cell.hash(&mut hasher);
            }
            continue;
        }
        // When: `row_index` reaches either selection boundary, use that boundary's column; intermediate rows use their full width.
        let start = if row_index == first_row { usize::from(first_col) } else { 0 };
        let end = if row_index == last_row {
            usize::from(last_col).saturating_add(1)
        } else {
            // When: `row_index != last_row`, hash the full intermediate-row width.
            row.len()
        };
        start.min(row.len()).hash(&mut hasher);
        end.min(row.len()).hash(&mut hasher);
        // The first row's own incoming mark joins it to an unselected
        // predecessor, so only later rows' marks shape the copied text.
        (row_index != first_row && row.soft_wrapped_from_previous()).hash(&mut hasher);
        for cell in row.get_range(start.min(row.len()), end.min(row.len())) {
            cell.hash(&mut hasher);
        }
    }
    let content = hasher.finish();
    Some(SelectionContentFingerprint { screen_epoch: grid.screen_epoch(), content })
}

/// Whether a selection must be dropped because content changed underneath it.
///
/// Mirrors WezTerm's changed-since-selection rule: compare only rows whose
/// cell-content sequence is newer than the selection's baseline, then clear
/// only when those rows intersect the selected absolute-row range. Cursor
/// motion and presentation-only dirtiness do not advance the content sequence.
///
/// Live visible row `r` maps to `scrollback_len + r`, not to the user's current
/// viewport. On the primary screen that lets a selected row move into history
/// without invalidation; on the alternate screen `scrollback_len` is zero, so a
/// TUI repaint of a fixed row invalidates exactly that row.
#[must_use]
pub fn revalidate_selection(selection: &mut Selection, pane_id: u64, grid: &Grid) -> bool {
    if selection.pane_id != Some(pane_id) || selection.on_alt_screen != grid.is_alt() {
        // When: pane_id or on_alt_screen no longer matches the grid, the rows
        // behind the selection are unrelated and it must be dropped.
        return true;
    }

    let evicted = grid.scrollback_evicted().saturating_sub(selection.scrollback_evicted);
    if !selection.on_alt_screen && evicted > 0 {
        // When: evicted counts rows dropped from scrollback since the endpoints
        // were recorded, so rebase them before comparing changed rows.
        let ((first_row, _), _) = selection.normalized();
        if first_row < evicted {
            // When: first_row names a line already evicted, the selection's
            // text is gone and the range cannot be rebased.
            return true;
        }
        selection.start.0 -= evicted;
        selection.end.0 -= evicted;
        selection.scrollback_evicted = grid.scrollback_evicted();
    }
    if selection.is_empty() {
        // When: `selection.is_empty()` remains true after identity and eviction
        // updates, retain the rebased point anchor without hashing a highlight.
        return false;
    }

    let ((first_row, _), (last_row, _)) = selection.normalized();
    if grid.selection_content_key().is_some_and(|(_, seq)| seq == selection.content_seq) {
        // When: content_seq is current, no retained stamp is newer. This is not an identity check.
        return false;
    }
    // Clip before walking: headless callers can supply endpoints beyond the retained grid.
    let bottom = grid.scrollback_len() as u64 + u64::from(grid.rows);
    let end = last_row.saturating_add(1).min(bottom);
    let intersects_changed_row = (first_row..end).any(|row| {
        #[cfg(test)]
        selection_work_tests::VISITS.set(selection_work_tests::VISITS.get() + 1);
        grid.row_content_seq_at_abs(row).is_some_and(|stamp| stamp > selection.content_seq)
    });
    if !intersects_changed_row {
        // When: `intersects_changed_row` is false, avoid hashing untouched selected cells.
        return false;
    }
    match selection.content_fingerprint {
        Some(expected) if selection_content_fingerprint(selection, grid) == Some(expected) => {
            selection.content_seq = grid.content_seq();
            false
        }
        Some(_) | None => true,
    }
}

#[cfg(test)]
#[path = "selection_wide_tests.rs"]
mod selection_wide_tests;

#[cfg(test)]
#[path = "selection_padding_tests.rs"]
mod selection_padding_tests;

#[cfg(test)]
#[path = "selection_tests.rs"]
mod selection_tests;

#[cfg(test)]
#[path = "selection_work_tests.rs"]
mod selection_work_tests;

#[path = "selection_block.rs"]
mod selection_block;
pub use selection_block::{block_columns, block_extent_counted};

#[path = "selection_words.rs"]
mod selection_words;
pub use selection_words::{is_word_char, word_bounds};
