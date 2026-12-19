use super::*;
use sonicterm_render_model::boundary::grid::grid::Color;

/// A cell of `character` with `flags` and foreground `fg`, no extras.
fn cell(character: char, flags: CellFlags, fg: Color) -> Cell {
    Cell::plain(character, fg, Color::Default, flags)
}

/// A wide character's continuation cell, as the grid stores it after the lead.
fn continuation(flags: CellFlags) -> Cell {
    cell(' ', flags | CellFlags::WIDE_CONT, Color::Default)
}

/// The run boundaries, styles and columns of a row whose colours change inside one style:
/// - `ab` normal, `c` bold red, `d` bold blue, `e` italic, a wide `中` italic (its continuation
///   dropped), `f` bold italic.
///
/// Colour does not split a run, the continuation is not a visible cell, and every visible cell
/// keeps its original column.
#[test]
fn runs_split_on_bold_and_italic_only_and_keep_original_columns() {
    let italic = CellFlags::ITALIC;
    let row = Row::from_flat(vec![
        cell('a', CellFlags::empty(), Color::Default),
        cell('b', CellFlags::empty(), Color::Default),
        cell('c', CellFlags::BOLD, Color::Indexed(1)),
        cell('d', CellFlags::BOLD, Color::Indexed(4)),
        cell('e', italic, Color::Default),
        cell('中', italic | CellFlags::WIDE, Color::Default),
        continuation(italic),
        cell('f', CellFlags::BOLD | italic, Color::Default),
    ]);
    let cells = visible_cells(&row);
    let columns: Vec<u16> = cells.iter().map(|(col, _)| *col).collect();
    assert_eq!(columns, [0, 1, 2, 3, 4, 5, 7], "the continuation at column 6 is dropped");

    let runs: Vec<(Vec<u16>, bool, bool)> = row_shape_runs(&cells)
        .map(|run| {
            let cols = run.cells.iter().map(|(col, _)| *col).collect();
            (cols, run.style.bold, run.style.italic)
        })
        .collect();
    assert_eq!(
        runs,
        [
            (vec![0, 1], false, false),
            (vec![2, 3], true, false),
            (vec![4, 5], false, true),
            (vec![7], true, true),
        ]
    );
}

/// An empty row has no runs, and a row of one style is one run holding every visible cell.
#[test]
fn an_empty_row_has_no_runs_and_one_style_is_one_run() {
    let empty = Row::from_flat(Vec::new());
    assert_eq!(row_shape_runs(&visible_cells(&empty)).count(), 0);
    let plain = Row::from_flat(vec![cell('x', CellFlags::empty(), Color::Default); 5]);
    let cells = visible_cells(&plain);
    let runs: Vec<usize> = row_shape_runs(&cells).map(|run| run.cells.len()).collect();
    assert_eq!(runs, [5]);
}

/// Count the borrowed list and run traversal only. Each entry must still point at its
/// original cell, and each run must borrow the next slice rather than copying entries.
#[track_caller]
fn visible_list_allocations(row: &Row, mut columns: impl Iterator<Item = usize>) -> usize {
    let ((), allocations) = crate::lib_tests::allocations_of(|| {
        let cells = visible_cells(row);
        let mut start = 0;
        for run in row_shape_runs(&cells) {
            let end = start + run.cells.len();
            assert!(end > start && std::ptr::eq(run.cells, &cells[start..end]));
            for &(column, source) in run.cells {
                let expected = columns.next().expect("unexpected extra cell");
                assert_eq!(usize::from(column), expected);
                assert!(std::ptr::eq(source, &row[expected]));
            }
            start = end;
        }
        assert_eq!(start, cells.len());
        assert_eq!(columns.next(), None);
    });
    allocations
}

/// A fresh heap list is the positive control. Common ASCII rows need no heap storage,
/// including the last eligible column at the inline boundary.
#[test]
fn visible_list_common_rows_allocate_nothing() {
    let plain = cell('x', CellFlags::empty(), Color::Default);
    let (control, calls) = crate::lib_tests::allocations_of(|| vec![(0u16, &plain); 80]);
    assert_eq!(std::hint::black_box(&control).len(), 80);
    assert_eq!(calls, 1);
    let counts = [0, 1, 40, 80, 120, 128].map(|width| {
        let row = Row::from_flat(vec![plain.clone(); width]);
        visible_list_allocations(&row, 0..width)
    });
    assert_eq!(counts, [0; 6]);
}

/// Crossing the inline boundary must not repeatedly grow the list or lose its prefix.
#[test]
fn visible_list_long_rows_allocate_at_most_once() {
    let counts = [129, 256, 4096].map(|width| {
        let row = Row::from_flat(vec![cell('x', CellFlags::empty(), Color::Default); width]);
        visible_list_allocations(&row, 0..width)
    });
    assert!(counts.iter().all(|&calls| calls <= 1), "allocation counts: {counts:?}");
}

/// Image gaps and wide continuations do not consume inline slots. A wide lead bridges
/// its continuation, while the marked letter and the arrow keep their shaping triggers.
#[test]
fn visible_list_sparse_rows_count_only_eligible_cells() {
    let plain = CellFlags::empty();
    let bold = CellFlags::BOLD;
    let placeholder = sonicterm_render_model::kitty_placeholder::PLACEHOLDER;
    let mut input = vec![cell(placeholder, plain, Color::Default); 4096];
    input[0] = cell('a', plain, Color::Default);
    input[127] = cell('中', CellFlags::WIDE, Color::Default);
    input[128] = continuation(plain);
    input[129] = cell('b', plain, Color::Default);
    input[130] = cell('e', bold, Color::Default);
    input[130].set_extras(Some("\u{301}".into()));
    input[4094] = cell('-', bold, Color::Default);
    input[4095] = cell('>', bold, Color::Default);
    let row = Row::from_flat(input);
    let calls = visible_list_allocations(&row, [0, 127, 129, 130, 4094, 4095].into_iter());
    // Inspect owned text outside the allocation scope.
    assert_eq!(
        __row_shape_runs(&row),
        [
            ("a".to_owned(), false, false, true),
            ("中b".to_owned(), false, false, false),
            ("e\u{301}".to_owned(), true, false, false),
            ("->".to_owned(), true, false, false),
        ]
    );
    assert_eq!(calls, 0);
}

/// Measure only the two owned outputs, not fixture construction, run grouping or the oracle.
#[track_caller]
fn check_materialization(cells: &[(u16, &Cell)], expected: &str, expected_columns: &[u16]) {
    assert!(cells.is_empty() || !run_is_ascii_fast(cells));
    let ((text, columns), allocations) =
        crate::lib_tests::allocations_of(|| materialize_run_text(cells));
    assert_eq!(text, expected);
    assert_eq!(columns, expected_columns);
    assert_eq!(allocations, if cells.is_empty() { 0 } else { 2 }, "{expected:?}");
    let bytes = expected.len();
    assert_eq!((text.len(), text.capacity()), (bytes, bytes));
    assert_eq!((columns.len(), columns.capacity()), (bytes, bytes));
}

/// Empty input owns no storage. A single scalar and a short ASCII ligature trigger still need
/// exactly sized outputs on every call, even when the same input is materialized again.
#[test]
fn body_run_materialization_sizes_empty_and_short_inputs_exactly() {
    check_materialization(&[], "", &[]);
    let plain = CellFlags::empty();
    let accent = cell('é', plain, Color::Default);
    let dash = cell('-', plain, Color::Default);
    let arrow = cell('>', plain, Color::Default);
    for _ in 0..2 {
        check_materialization(&[(2, &accent)], "é", &[2, 2]);
        check_materialization(&[(4, &dash), (5, &arrow)], "->", &[4, 5]);
    }
}

/// The plain run is the cold allocation control. Adding a combining mark to every cell must
/// preserve the two allocations and map all four UTF-8 bytes to the same original column.
#[test]
fn body_run_materialization_allocates_only_text_and_columns() {
    let plain = cell('é', CellFlags::empty(), Color::Default);
    let mut marked = plain.clone();
    marked.set_extras(Some("\u{301}".into()));
    for (lead, cluster) in [(&plain, "é"), (&marked, "é\u{301}")] {
        let cells: Vec<_> = (0u16..16).map(|column| (column, lead)).collect();
        let expected: Vec<_> =
            (0u16..16).flat_map(|column| std::iter::repeat_n(column, cluster.len())).collect();
        check_materialization(&cells, &cluster.repeat(16), &expected);
    }
}

/// Wide continuations disappear without renumbering columns. The four-byte emoji and its
/// joiner, medical symbol and variation selector all belong to the same thirteen-byte cluster.
#[test]
fn body_run_materialization_keeps_mixed_cluster_columns() {
    let plain = CellFlags::empty();
    let mut emoji = cell('\u{1f469}', CellFlags::WIDE, Color::Default);
    emoji.set_extras(Some("\u{200d}\u{2695}\u{fe0f}".into()));
    let mut combining = cell('e', plain, Color::Default);
    combining.set_extras(Some("\u{301}".into()));
    let row = Row::from_flat(vec![
        cell('a', plain, Color::Default),
        cell('中', CellFlags::WIDE, Color::Default),
        continuation(plain),
        emoji,
        continuation(plain),
        combining,
        cell('z', plain, Color::Default),
    ]);
    let cells = visible_cells(&row);
    let mut runs = row_shape_runs(&cells);
    let run = runs.next().expect("one mixed style run");
    assert!(runs.next().is_none());
    check_materialization(
        run.cells,
        "a中\u{1f469}\u{200d}\u{2695}\u{fe0f}e\u{301}z",
        &[0, 1, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 5, 5, 5, 6],
    );
}

/// The materializer appends each cell's character then its extras and records the cell's
/// original column once per UTF-8 byte: `e` plus a combining acute (1 + 2 bytes) at column 3,
/// then a wide `中` (3 bytes) at column 4 whose continuation is not a visible cell, then `z`.
#[test]
fn materialized_text_keeps_extras_and_maps_every_byte_to_its_column() {
    let mut accented = cell('e', CellFlags::empty(), Color::Default);
    accented.set_extras(Some("\u{301}".into()));
    let row = Row::from_flat(vec![
        cell(' ', CellFlags::empty(), Color::Default),
        cell(' ', CellFlags::empty(), Color::Default),
        cell(' ', CellFlags::empty(), Color::Default),
        accented,
        cell('中', CellFlags::WIDE, Color::Default),
        continuation(CellFlags::empty()),
        cell('z', CellFlags::empty(), Color::Default),
    ]);
    let cells = visible_cells(&row);
    let (text, cell_cols) = materialize_run_text(&cells[3..]);
    assert_eq!(text, "e\u{301}中z");
    assert_eq!(cell_cols, [3, 3, 3, 4, 4, 4, 6]);
}

/// A cell carrying 32 combining marks (one lead byte plus 64 extras bytes) materializes its whole
/// cluster, and maps every one of its 65 bytes to the cell's column.
#[test]
fn a_long_combining_cluster_materializes_whole() {
    let mut heavy = cell('e', CellFlags::empty(), Color::Default);
    let marks = "\u{301}".repeat(32);
    heavy.set_extras(Some(marks.as_str().into()));
    let row = Row::from_flat(vec![cell(' ', CellFlags::empty(), Color::Default), heavy]);
    let cells = visible_cells(&row);
    let (text, cell_cols) = materialize_run_text(&cells[1..]);
    assert_eq!(text, format!("e{marks}"));
    assert_eq!(text.len(), 65);
    assert_eq!(cell_cols, vec![1u16; 65]);
}

/// The inspector reports each run's exact text, padding included, its style and whether the
/// emitter takes the ASCII fast path for it:
/// - a bold plain-letter run is fast;
/// - a normal run holding a wide `中` is shaped, and the padding after it joins it;
/// - a normal ligature trigger (`->`) is shaped even though it is ASCII.
#[test]
fn the_inspector_reports_texts_styles_and_ascii_fast_flags() {
    let normal = CellFlags::empty();
    let mut cells = vec![
        cell('a', CellFlags::BOLD, Color::Default),
        cell('b', CellFlags::BOLD, Color::Default),
    ];
    cells.push(cell('中', CellFlags::WIDE, Color::Default));
    cells.push(continuation(normal));
    cells.extend(std::iter::repeat_n(cell(' ', normal, Color::Default), 3));
    assert_eq!(
        __row_shape_runs(&Row::from_flat(cells)),
        [("ab".to_owned(), true, false, true), ("中   ".to_owned(), false, false, false)]
    );
    let arrow = Row::from_flat(vec![
        cell('x', CellFlags::ITALIC, Color::Default),
        cell('-', normal, Color::Default),
        cell('>', normal, Color::Default),
        cell(' ', normal, Color::Default),
    ]);
    assert_eq!(
        __row_shape_runs(&arrow),
        [("x".to_owned(), false, true, true), ("-> ".to_owned(), false, false, false)]
    );
}

/// Kitty placeholder cells (U+10EEEE with row/column marks) are not text: they leave the shaped
/// cells, so no fallback search or tofu is drawn over the image, and the cells around them keep
/// their columns.
#[test]
fn kitty_placeholder_cells_are_not_shaped() {
    let mut placeholder = cell(
        sonicterm_render_model::kitty_placeholder::PLACEHOLDER,
        CellFlags::empty(),
        Color::Rgb(0, 0, 7),
    );
    placeholder.set_extras(Some("\u{0305}\u{0305}".into()));
    let row = Row::from_flat(vec![
        cell('a', CellFlags::empty(), Color::Default),
        placeholder.clone(),
        placeholder,
        cell('b', CellFlags::empty(), Color::Default),
    ]);
    let columns: Vec<u16> = visible_cells(&row).iter().map(|(col, _)| *col).collect();
    assert_eq!(columns, [0, 3]);
}

/// A placeholder between two characters splits the run, so `-` and `>` on either side of an image
/// are shaped apart and never form the `->` ligature across it.
#[test]
fn a_placeholder_gap_splits_the_shaping_run() {
    let mut placeholder = cell(
        sonicterm_render_model::kitty_placeholder::PLACEHOLDER,
        CellFlags::empty(),
        Color::Rgb(0, 0, 7),
    );
    placeholder.set_extras(Some("\u{0305}\u{0305}".into()));
    let row = Row::from_flat(vec![
        cell('-', CellFlags::empty(), Color::Default),
        placeholder,
        cell('>', CellFlags::empty(), Color::Default),
    ]);
    let cells = visible_cells(&row);
    let runs: Vec<Vec<u16>> =
        row_shape_runs(&cells).map(|run| run.cells.iter().map(|(col, _)| *col).collect()).collect();
    assert_eq!(runs, vec![vec![0], vec![2]]);
}
