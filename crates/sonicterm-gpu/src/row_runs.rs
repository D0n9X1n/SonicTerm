//! A row's style runs: the grouping the row emitter shapes, shared with a diagnostic inspector.
//!
//! A row is reduced to its visible cells (wide continuations dropped, original columns kept), and
//! those cells are cut into runs wherever bold or italic changes; colour never splits a run. A run
//! is a borrowed slice of the visible cells, so grouping allocates nothing per run. Only a run that
//! is actually shaped has its text built, by [`materialize_run_text`]; the emitter calls it after
//! the ASCII fast path and the no-font-stack check, so neither of those builds any text.

use sonicterm_render_model::boundary::grid::grid::{Cell, CellFlags, Row};
use sonicterm_text::shape::{run_is_ascii_fast, RunStyle};

/// One style run: its cells, borrowed from the row's visible cells in increasing column order,
/// and the bold/italic style every one of them carries.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapeRun<'row, 'cells> {
    /// The run's `(column, cell)` entries, a slice of [`visible_cells`]'s list.
    pub(crate) cells: &'cells [(u16, &'row Cell)],
    /// The style that bounds the run.
    pub(crate) style: RunStyle,
}

const INLINE_CELLS: usize = 128;

/// One row's borrowed shaping input. Boxing the inline array would allocate on common misses.
#[allow(clippy::large_enum_variant)]
pub(crate) enum VisibleCells<'row> {
    Inline { entries: [(u16, &'row Cell); INLINE_CELLS], used: usize },
    Spill(Vec<(u16, &'row Cell)>),
}

impl<'row> std::ops::Deref for VisibleCells<'row> {
    type Target = [(u16, &'row Cell)];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Inline { entries, used } => &entries[..*used],
            Self::Spill(entries) => entries,
        }
    }
}

/// The row's visible cells with their original column indices: every cell except a wide
/// character's continuation, which belongs to the cell before it, a concealed cell, which shows
/// only its background, and a kitty placeholder cell, whose picture the image phase draws. A
/// placeholder is an unassigned private-use codepoint, so shaping it would only search every fallback
/// font and draw tofu over the image.
pub(crate) fn visible_cells(row: &Row) -> VisibleCells<'_> {
    let eligible = |cell: &Cell| {
        !cell.flags.intersects(CellFlags::WIDE_CONT | CellFlags::HIDDEN)
            && !sonicterm_render_model::kitty_placeholder::is_placeholder(cell)
    };
    let mut visible = row.iter().enumerate().filter(|(_, cell)| eligible(cell));
    let Some((col, first)) = visible.next() else {
        // When: no visible cell can seed the array, an empty Vec needs no allocation.
        return VisibleCells::Spill(Vec::new());
    };
    // Only the used prefix is exposed. Padding repeats a reference, never the cell's extras.
    let mut entries = [(col as u16, first); INLINE_CELLS];
    let mut used = 1;
    for (col, cell) in visible.by_ref().take(INLINE_CELLS - 1) {
        entries[used] = (col as u16, cell);
        used += 1;
    }
    let Some((col, cell)) = visible.next() else {
        // When: `visible.next()` is `None`, no cell beyond the inline prefix needs a heap list.
        return VisibleCells::Inline { entries, used };
    };
    // Count only the unvisited suffix so a sparse row spills once without reserving its raw width.
    let remaining = row.get_range(col + 1, row.len()).filter(|cell| eligible(cell)).count();
    let mut spill = Vec::with_capacity(used + 1 + remaining);
    spill.extend_from_slice(&entries);
    spill.push((col as u16, cell));
    spill.extend(visible.map(|(col, cell)| (col as u16, cell)));
    VisibleCells::Spill(spill)
}

/// Cut `cells` into style runs, in order. Each run extends while bold and italic hold and ends at
/// the first cell of another style; foreground, background and other attributes do not split it.
/// A column gap also ends a run: the cells between were left out (concealed, or a kitty placeholder),
/// and text on either side of them must not shape together into a ligature across them.
/// Every cell lands in exactly one run, and no run is empty.
pub(crate) fn row_shape_runs<'row, 'cells>(
    cells: &'cells [(u16, &'row Cell)],
) -> impl Iterator<Item = ShapeRun<'row, 'cells>> {
    let mut run_start = 0;
    std::iter::from_fn(move || {
        let first = cells.get(run_start)?;
        let style = RunStyle::from_cell(first.1);
        let run_end = cells[run_start..]
            .windows(2)
            .position(|pair| {
                let [(prev_col, prev), (col, cell)] = pair else {
                    // When: windows(2) yields a pair, so this arm is unreachable; it ends the run defensively.
                    return true;
                };
                let width = if prev.flags.contains(CellFlags::WIDE) { 2 } else { 1 };
                RunStyle::from_cell(cell) != style || *col != prev_col.saturating_add(width)
            })
            .map_or(cells.len(), |offset| run_start + offset + 1);
        let run = ShapeRun { cells: &cells[run_start..run_end], style };
        run_start = run_end;
        Some(run)
    })
}

#[cfg(test)]
thread_local! {
    /// Runs materialized on this thread; tests read it to pin which paths build text.
    static MATERIALIZED_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Runs [`materialize_run_text`] has built on this thread, for tests.
#[cfg(test)]
pub(crate) fn materialized_runs() -> u64 {
    MATERIALIZED_RUNS.with(std::cell::Cell::get)
}

/// The text a run is shaped from and, for each of its UTF-8 bytes, the column of the cell that
/// byte came from: each cell's character then its extras, in order, the cell's original column
/// recorded once per byte appended.
pub(crate) fn materialize_run_text(cells: &[(u16, &Cell)]) -> (String, Vec<u16>) {
    #[cfg(test)]
    MATERIALIZED_RUNS.with(|count| count.set(count.get() + 1));
    // Both buffers grow by the cluster's UTF-8 byte count, not its display width.
    let byte_count =
        cells.iter().map(|(_, cell)| cell.ch.len_utf8() + cell.extras().map_or(0, str::len)).sum();
    let mut text = String::with_capacity(byte_count);
    let mut cell_cols = Vec::with_capacity(byte_count);
    for (col, cell) in cells {
        text.push(cell.ch);
        if let Some(extras) = cell.extras() {
            text.push_str(extras);
        }
        cell_cols.resize(text.len(), *col);
    }
    (text, cell_cols)
}

/// Test hook: the style runs the row emitter cuts `row` into, as `(text, bold, italic,
/// ascii_fast)`, through the emitter's own grouping, ASCII fast-path predicate and text
/// materializer. Every run's text is built here, ASCII runs included, which the emitter never
/// does for them; nothing is resolved or shaped. Not a supported API.
#[doc(hidden)]
#[must_use]
pub fn __row_shape_runs(row: &Row) -> Vec<(String, bool, bool, bool)> {
    let cells = visible_cells(row);
    row_shape_runs(&cells)
        .map(|run| {
            let (text, _) = materialize_run_text(run.cells);
            (text, run.style.bold, run.style.italic, run_is_ascii_fast(run.cells))
        })
        .collect()
}

#[cfg(test)]
#[path = "row_runs_tests.rs"]
mod row_runs_tests;
