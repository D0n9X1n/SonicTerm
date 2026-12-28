//! Maximum geometry under the grid heap suite's thread-local counting allocator.

use super::{
    alloc_events, budget, plain, Cell, CellFlags, CountCell, Grid, HyperlinkId, Line, LOCAL_BYTES,
};
use sonicterm_grid::grid::{Color, UnderlineStyle, MAX_CELL_EXTRAS_BYTES};

/// No other test thread's allocations can mask a missing header, rare box or slot vector.
pub(super) fn check_view_heap(grid: &Grid, baseline: isize) {
    let owned = grid.retained_amount();
    assert_eq!(owned, grid.retained_amount_by_region().total());
    let extra = grid.view_retention().retained_amount();
    assert_eq!(extra.items, 0);
    assert_eq!(LOCAL_BYTES.with(CountCell::get) - baseline, (owned.bytes + extra.bytes) as isize);
}

/// Every cell in one generation owns both rare allocations. The next generation uses
/// plain cells so releasing the wrong backing cannot produce the expected byte delta.
pub(super) fn maximum_generations() {
    let mut rich = plain('a');
    rich.set_hyperlink(Some(HyperlinkId(7)));
    rich.set_underline_style(UnderlineStyle::Curly);
    rich.set_underline_color(Some(Color::Rgb(3, 4, 5)));
    rich.set_extras(Some("\u{0301}".repeat(MAX_CELL_EXTRAS_BYTES / 2).into_boxed_str()));
    let held = || LOCAL_BYTES.with(CountCell::get);
    for reverse in [false, true] {
        let baseline = held();
        let mut grid = Grid::new(4096, 128);
        let receipt = grid.view_retention();
        let empty = receipt.retained_amount();
        // The prototype cell predates the baseline. Only independent row payloads count.
        let plain_bytes = held();
        for row in 0..grid.rows {
            grid.row_mut(row).as_flat_slice_mut().fill(rich.clone());
        }
        let rare = usize::try_from(held() - plain_bytes).unwrap();
        assert!(rare >= 4096 * 128 * MAX_CELL_EXTRAS_BYTES);
        let plain_generation = grid.view_allocation_bytes(None) + 4096 * 128 * size_of::<Cell>();
        let first = grid.freeze_view(None);
        check_view_heap(&grid, baseline);
        for row in 0..grid.rows {
            grid.row_mut(row).as_flat_slice_mut().fill(plain('b'));
        }
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + plain_generation + rare);
        check_view_heap(&grid, baseline);
        let second = grid.freeze_view(None);
        // Moving a pinned row to history is not a displacement. The saved primary's
        // history must be exhausted when admitting the full alternate screen.
        grid.scroll_up(128);
        assert_eq!(grid.scrollback_len(), 128);
        assert!(std::ptr::eq(grid.scrollback_row(0).unwrap(), second.row_at_abs(0).unwrap()));
        check_view_heap(&grid, baseline);
        for row in 0..grid.rows {
            grid.row_mut(row).as_flat_slice_mut().fill(plain('c'));
        }
        grid.enter_alt_screen();
        assert_eq!(grid.primary_screen().scrollback_len(), 0);
        assert_eq!(grid.scrollback_evicted(), 128);
        let both = empty.bytes + 2 * plain_generation + rare;
        assert_eq!(receipt.retained_amount().bytes, both);
        check_view_heap(&grid, baseline);
        for width in [80, 4096] {
            grid.resize(width, 128);
            assert_eq!(grid.primary_screen().scrollback_len(), 0);
            assert_eq!(receipt.retained_amount().bytes, both);
            assert!(held() - baseline > budget() as isize);
            check_view_heap(&grid, baseline);
        }
        grid.leave_alt_screen();
        // The cursor is on the first line, so the narrow screen kept 128 rows from there on: two lines of
        // 52 rows and 24 rows of the third. The wide one joined them again.
        let text = |row: &Line| row.iter().take_while(|cell| cell.ch == 'c').count();
        assert!(grid.rows_iter().take(4).map(text).eq([4096, 4096, 24 * 80, 0]));
        assert!(grid.rows_iter().skip(4).all(|row| text(row) == 0));
        check_view_heap(&grid, baseline);
        for abs in 0..128 {
            assert!(first.row_at_abs(abs).unwrap().iter().all(|cell| *cell == rich));
            assert!(second.row_at_abs(abs).unwrap().iter().all(|cell| cell.ch == 'b'));
        }
        let (early, late) = if reverse { (second, first) } else { (first, second) };
        drop(early);
        let remaining = plain_generation + if reverse { rare } else { 0 };
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + remaining);
        check_view_heap(&grid, baseline);
        drop(late);
        assert_eq!(receipt.retained_amount(), empty);
        check_view_heap(&grid, baseline);
        assert!(held() - baseline < budget() as isize);
        drop((grid, receipt));
        assert_eq!(held(), baseline);
    }
}

/// Compare signed allocator deltas on the same stream with and without display publication.
pub(super) fn stream_snapshot_heap() {
    for (cols, rows, depth, text_len) in [
        (321, 59, 425, 28),
        (125, 30, 47, 28),
        (250, 70, 4124, 79),
        (80, 24, 2048, 40),
        (125, 70, 4096, 127),
    ] {
        let measure = |display: bool| {
            let baseline = LOCAL_BYTES.with(CountCell::get);
            let mut grid = Grid::new(cols, rows);
            grid.set_scrollback_limit(depth);
            let capture = |grid: &mut Grid| {
                if display {
                    grid.freeze_display_view(None)
                } else {
                    grid.freeze_view(None)
                }
            };
            let mut previous = capture(&mut grid);
            for index in 0..depth + usize::from(rows) {
                let row = grid.row_mut(rows - 1);
                for (column, cell) in row.iter_mut().take(text_len).enumerate() {
                    cell.ch = char::from(b'a' + ((index + column) % 26) as u8);
                }
                grid.scroll_up(1);
                grid.compact_cold_history();
                previous = capture(&mut grid);
            }
            assert_eq!(grid.scrollback_len(), depth);
            assert_eq!(grid.budget_trimmed_rows(), 0);
            check_view_heap(&grid, baseline);
            let retained = LOCAL_BYTES.with(CountCell::get) - baseline;
            let allocations = alloc_events();
            grid.goto(0, 0);
            grid.put_char('!', Color::Default, Color::Default, CellFlags::empty());
            assert_eq!(alloc_events() - allocations, 1, "only the writable buffer");
            assert_ne!(previous.row_at_abs(depth as u64).unwrap()[0].ch, '!');
            assert_eq!(grid.row(0)[0].ch, '!');
            let original = previous.row_at_abs(depth as u64).unwrap();
            assert!(grid.row(0).iter().skip(1).eq(original.iter().skip(1)));
            check_view_heap(&grid, baseline);
            drop((grid, previous));
            assert_eq!(LOCAL_BYTES.with(CountCell::get), baseline);
            retained
        };
        let raw = measure(false);
        let display = measure(true);
        eprintln!(
            "stream {cols}x{rows} depth={depth} columns={text_len} raw={raw} display={display}"
        );
        assert!(display <= raw);
        if text_len == 28 {
            assert!(display * 2 < raw);
        }
    }
}

// Fill a whole predecessor to generate a genuine soft wrap into row two. Every other
// row is short enough for display packing. Move up from the bottom before editing.
fn edit_fixture() -> Grid {
    let mut grid = Grid::new(80, 4);
    for (row, text) in [(0, "top line"), (1, "abcdefghij"), (3, "bottom line")] {
        grid.goto(row, 0);
        if row == 1 {
            for _ in 0..80 {
                grid.put_char('p', Color::Default, Color::Default, CellFlags::empty());
            }
        }
        for character in text.chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
    assert!(grid.row(2).soft_wrapped_from_previous());
    grid.clear_dirty();
    grid
}

/// Count only the operation itself. An unpinned flat oracle pays for the combining
/// mark's string and rare box, but never for a row buffer. ED1 and ED2 also detach
/// the full-width predecessor when pinned. EL0 and EL2 blank a row of text codes in place, and
/// copy the codes of a pinned one: their header and their bytes. Compare every cell and incoming
/// wrap bit.
pub(super) fn packed_edits() {
    use sonicterm_grid::line::LineStorage;
    type Edit = fn(&mut Grid);
    let cases: [(&str, Edit, usize, bool); 11] = [
        (
            "overwrite",
            |grid| grid.put_char('!', Color::Default, Color::Default, CellFlags::empty()),
            1,
            false,
        ),
        (
            "combine",
            |grid| grid.put_char('\u{301}', Color::Default, Color::Default, CellFlags::empty()),
            1,
            false,
        ),
        ("EL0", Grid::erase_line_to_end, 0, false),
        ("EL1", Grid::erase_line_to_start, 1, false),
        ("EL2", Grid::erase_line, 0, false),
        ("ED0", Grid::erase_below, 1, false),
        ("ED1", Grid::erase_above, 2, true),
        ("ED2", Grid::erase_screen, 3, true),
        ("ECH", |grid| grid.erase_cells(2, 4, 3), 1, false),
        ("ICH", |grid| grid.insert_cells(2, 4, 3), 1, false),
        ("DCH", |grid| grid.delete_cells(2, 4, 3), 1, false),
    ];
    for (name, edit, expansions, touches_predecessor) in cases {
        for pinned in [false, true] {
            let mut oracle = edit_fixture();
            let original = oracle.rows_iter().cloned().collect::<Vec<_>>();
            oracle.goto(2, 4);
            let before = alloc_events();
            edit(&mut oracle);
            let payload = alloc_events() - before;
            let baseline = LOCAL_BYTES.with(CountCell::get);
            let mut grid = edit_fixture();
            let view = grid.freeze_display_view(None);
            for (index, line) in grid.rows_iter().enumerate() {
                assert_eq!(matches!(line.storage(), LineStorage::Packed { .. }), index != 1);
                assert_eq!(view.row_at_abs(index as u64), Some(&original[index]));
            }
            let held = pinned.then_some(view);
            grid.goto(2, 4);
            let before = alloc_events();
            edit(&mut grid);
            let actual = alloc_events() - before;
            let blanks_codes = ["EL0", "EL2", "ED0"].contains(&name);
            let copies = usize::from(pinned && touches_predecessor)
                + 2 * usize::from(pinned && blanks_codes);
            let expected = payload + expansions + copies;
            assert_eq!(actual, expected, "{name} pinned={pinned} payload={payload}");
            assert_eq!(grid.row(2).storage().is_flat(), !blanks_codes, "{name}");
            assert!(grid.rows_iter().eq(oracle.rows_iter()), "{name} pinned={pinned}");
            assert!(grid.dirty_rows().eq(oracle.dirty_rows()));
            assert_eq!(grid.cursor, oracle.cursor);
            if name == "overwrite" {
                assert_eq!(grid.row(2)[4].ch, '!');
                for (column, cell) in grid.row(2).iter().enumerate() {
                    if column != 4 {
                        assert_eq!(cell, &original[2][column]);
                    }
                }
            } else if name == "combine" {
                assert_eq!(grid.row(2)[3].extras(), Some("\u{301}"));
                assert_eq!(grid.row(2)[4], original[2][4]);
            } else if name == "ED1" {
                assert!(!grid.row(2).soft_wrapped_from_previous());
            }
            if let Some(view) = &held {
                for (index, row) in original.iter().enumerate() {
                    assert_eq!(view.row_at_abs(index as u64), Some(row), "{name} row={index}");
                }
            }
            check_view_heap(&grid, baseline);
            drop((grid, held));
            assert_eq!(LOCAL_BYTES.with(CountCell::get), baseline);
        }
    }
}
