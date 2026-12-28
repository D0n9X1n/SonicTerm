//! Deterministic screen cells from package builds, shell output and multilingual editing.

use super::heap_counter::{live, PEAK};
use super::history_rows::{
    share_letters, share_style, write_row, BUILD, BUILD_COLOR, COLUMNS, DEPTH, EDITOR, ROWS, SHELL,
};
use super::{check_view_heap, is_packed, Cell, CellFlags, Color, Grid};

/// Fill a grid with text carrying grapheme extras, the way accented or ZWJ
/// emoji output does.
///
/// Each lead character is followed by `marks` zero-width combining marks. Those
/// do not advance the cursor; they are appended to the lead cell's extras. A few
/// fit in the cell's rare-attribute box, and more take a heap allocation per cell
/// that neither the cell's nor the box's own size describes.
pub(super) fn fill_with_extras(cols: u16, rows: u32, marks: usize) -> Grid {
    let mut grid = Grid::new(cols, 24);
    grid.set_scrollback_limit(usize::MAX);
    for _ in 0..rows {
        for _ in 0..cols {
            grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
            for _ in 0..marks {
                // U+0301 COMBINING ACUTE ACCENT: zero width, 2 bytes UTF-8.
                grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
            }
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Flat,
    Prefix,
    Production,
}

/// A released scratch buffer distinguishes a high-water measurement from a final balance.
pub(super) fn check_peak() {
    let before = live();
    PEAK.set(before);
    let mut scratch = vec![1u8; 4096];
    scratch.reserve_exact(4096);
    std::hint::black_box(&scratch);
    let reserved = scratch.capacity();
    drop(scratch);
    assert_eq!(live(), before);
    assert_eq!(PEAK.get() - before, reserved as isize);
}

/// A pin suppresses ordinary ejection compaction. Promote each page exactly once on
/// every path so the controls pay the same Arc headers and history spine as production.
fn measure(lines: &[&str], form: Form) -> (Grid, usize, usize) {
    let before = live();
    PEAK.set(before);
    let mut grid = Grid::new(COLUMNS, ROWS);
    grid.set_scrollback_limit(DEPTH);
    for start in (0..DEPTH).step_by(usize::from(ROWS)) {
        for row in 0..ROWS {
            write_row(&mut grid, row, lines[(start + usize::from(row)) % lines.len()]);
            // Take the same mutable borrow in every arm so all content stamps match.
            let line = grid.row_mut(row);
            if form == Form::Prefix {
                drop(line.compress_releasing().or_else(|| line.try_trim()));
            }
        }
        let pin = (form != Form::Production).then(|| grid.freeze_view(None));
        grid.scroll_up(ROWS);
        drop(pin);
        if form == Form::Production {
            drop(grid.freeze_view(Some(start as u64)));
        }
    }
    let retained = usize::try_from(live() - before).unwrap();
    let peak = usize::try_from(PEAK.get() - before).unwrap();
    assert_eq!(grid.scrollback_len(), DEPTH);
    assert_eq!((grid.scrollback_evicted(), grid.budget_trimmed_rows()), (0, 0));
    check_view_heap(&grid, before);
    assert!(peak >= retained, "{form:?}: peak {peak} below retained {retained}");
    (grid, retained, peak)
}

/// Report both comparisons. A flat baseline alone does not establish an incremental
/// improvement over the existing uniform and prefix encodings.
pub(super) fn compare() {
    share_style(&Cell::plain('x', BUILD_COLOR, Color::Default, CellFlags::empty()));
    let mixed = [BUILD, SHELL, EDITOR].concat();
    for (label, lines) in
        [("build", BUILD), ("shell", SHELL), ("editor", EDITOR), ("mixed", mixed.as_slice())]
    {
        share_letters(lines);
        let before = live();
        let (flat, flat_bytes, flat_peak) = measure(lines, Form::Flat);
        let (prefix, prefix_bytes, prefix_peak) = measure(lines, Form::Prefix);
        let (current, current_bytes, current_peak) = measure(lines, Form::Production);
        assert!(flat.scrollback_iter().all(|row| row.storage().is_flat()));
        assert!(prefix.scrollback_trimmed_rows() > 0);
        // Every corpus line ends in blanks, so production leaves none of them flat.
        assert!(current.scrollback_iter().any(is_packed));
        assert!(!current.scrollback_iter().any(|row| row.storage().is_flat()));
        assert!(current_bytes <= prefix_bytes, "{label}: {current_bytes} over {prefix_bytes}");
        let reads = super::alloc_events();
        for (index, row) in flat.scrollback_iter().enumerate() {
            assert_eq!(Some(row), prefix.scrollback_row(index));
            assert_eq!(Some(row), current.scrollback_row(index));
            let stamp = flat.row_content_seq_at_abs(index as u64);
            assert_eq!(prefix.row_content_seq_at_abs(index as u64), stamp);
            assert_eq!(current.row_content_seq_at_abs(index as u64), stamp);
        }
        assert_eq!(super::alloc_events(), reads, "borrowed reads must not materialize history");
        assert!(flat.rows_iter().eq(current.rows_iter()));
        assert!(flat.rows_iter().eq(prefix.rows_iter()));
        drop((current, prefix, flat));
        assert_eq!(live(), before, "{label}: residual allocation");
        let target = |control: usize| current_bytes * 5 <= control * 4;
        eprintln!(
            "history_corpus {label} rows={DEPTH} cols={COLUMNS} retained/peak \
             flat={flat_bytes}/{flat_peak} prefix={prefix_bytes}/{prefix_peak} \
             production={current_bytes}/{current_peak} saved_20pct_flat={} saved_20pct_prefix={}",
            target(flat_bytes),
            target(prefix_bytes)
        );
    }
}
