use super::*;

#[test]
fn erase_cells_splits_wide_char_cleanly() {
    let mut grid = Grid::new(10, 1);
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('文', Color::Default, Color::Default, CellFlags::empty());

    grid.erase_cells_with(0, 1, 1, Cell::default());

    assert_row_has_no_orphan_wide_cells(&grid);
    assert_eq!(grid.row(0)[0].ch, ' ');
    assert_eq!(grid.row(0)[1].ch, ' ');
}

#[test]
fn delete_cells_expands_single_cell_delete_to_full_wide_char() {
    let mut grid = Grid::new(12, 1);
    grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('文', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('b', Color::Default, Color::Default, CellFlags::empty());

    grid.delete_cells_with(0, 1, 1, Cell::default());

    assert_row_has_no_orphan_wide_cells(&grid);
    assert_eq!(grid.row(0)[0].ch, 'a');
    assert_eq!(grid.row(0)[1].ch, '文');
    assert!(grid.row(0)[1].flags.contains(CellFlags::WIDE));
    assert!(grid.row(0)[2].flags.contains(CellFlags::WIDE_CONT));
    assert_eq!(grid.row(0)[3].ch, 'b');
}

#[test]
fn delete_cells_from_wide_continuation_deletes_full_wide_char() {
    let mut grid = Grid::new(12, 1);
    grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('文', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('b', Color::Default, Color::Default, CellFlags::empty());

    grid.delete_cells_with(0, 2, 1, Cell::default());

    assert_row_has_no_orphan_wide_cells(&grid);
    assert_eq!(grid.row(0)[0].ch, 'a');
    assert_eq!(grid.row(0)[1].ch, '文');
    assert!(grid.row(0)[1].flags.contains(CellFlags::WIDE));
    assert!(grid.row(0)[2].flags.contains(CellFlags::WIDE_CONT));
    assert_eq!(grid.row(0)[3].ch, 'b');
}

#[test]
fn insert_cells_inside_wide_char_repairs_row() {
    let mut grid = Grid::new(12, 1);
    grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('文', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('b', Color::Default, Color::Default, CellFlags::empty());

    grid.insert_cells_with(0, 2, 1, Cell::default());

    assert_row_has_no_orphan_wide_cells(&grid);
}

fn assert_row_has_no_orphan_wide_cells(grid: &Grid) {
    let row = grid.row(0);
    for column in 0..grid.cols as usize {
        let flags = row[column].flags;
        if flags.contains(CellFlags::WIDE) {
            assert!(column + 1 < grid.cols as usize, "wide lead at row end");
            assert!(
                row[column + 1].flags.contains(CellFlags::WIDE_CONT),
                "wide lead without continuation at col {column}"
            );
        }
        if flags.contains(CellFlags::WIDE_CONT) {
            assert!(column > 0, "wide continuation at col 0");
            assert!(
                row[column - 1].flags.contains(CellFlags::WIDE),
                "wide continuation without lead at col {column}"
            );
        }
    }
}

#[test]
fn insert_cells_before_preserves_shifted_text() {
    // inserting blank cells must shift the EXISTING text right intact,
    // not blank the source cells before the shift. Pre-fix this dropped the
    // inserted-before text and kept only the originally-rightmost cell
    // ("0.1" + insert 2 at col 0 → "    1   " instead of "  0.1   ").
    let mut grid = Grid::new(8, 1);
    for character in "0.1".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.insert_cells_with(0, 0, 2, Cell::default());
    let after: String = grid.row(0).iter().map(|cell| cell.ch).collect();
    assert_eq!(after, "  0.1   ");
}

#[test]
fn insert_cells_mid_line_preserves_both_sides() {
    // Insert in the middle: "abcd" + insert 1 at col 2 → "ab cd ".
    let mut grid = Grid::new(6, 1);
    for character in "abcd".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.insert_cells_with(0, 2, 1, Cell::default());
    let after: String = grid.row(0).iter().map(|cell| cell.ch).collect();
    assert_eq!(after, "ab cd ");
}

#[test]
fn insert_cells_splitting_wide_pair_repairs_orphans() {
    // A wide glyph straddling the insertion point must not leave a dangling
    // lead/continuation. "中x" (中 occupies cols 0-1) + insert 1 at col 1
    // splits the pair; repair_wide_row blanks the orphaned lead and the
    // narrow 'x' (originally col 2) survives the shift.
    let mut grid = Grid::new(6, 1);
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());
    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
    grid.insert_cells_with(0, 1, 1, Cell::default());
    let after: String = grid.row(0).iter().map(|cell| cell.ch).collect();
    assert!(after.contains('x'), "narrow cell after the split must survive: {after:?}");
    // No dangling wide half: every WIDE_CONT must have a WIDE lead to its left.
    for column in 0..6 {
        if grid.row(0)[column].flags.contains(CellFlags::WIDE_CONT) {
            assert!(
                column > 0 && grid.row(0)[column - 1].flags.contains(CellFlags::WIDE),
                "orphaned wide continuation at col {column}: {after:?}"
            );
        }
    }
}

#[test]
fn insert_delete_and_erase_cells_preserve_row_width() {
    let mut grid = Grid::new(6, 1);
    for character in "abcdef".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }

    grid.insert_cells(0, 2, 2);
    assert_eq!(grid.row(0).len(), 6);
    grid.delete_cells(0, 1, 3);
    assert_eq!(grid.row(0).len(), 6);
    grid.erase_cells(0, 1, 2);
    assert_eq!(grid.row(0).len(), 6);
    assert_row_has_no_orphan_wide_cells(&grid);
}

/// Erasing a continuation row keeps its incoming wrap; erasing the wrapping row's last column revokes it.
#[test]
fn directional_erases_revoke_only_the_outgoing_wrap() {
    // "/tmp/file" on five columns wraps "file" onto row 1.
    let wrapped = || {
        let mut grid = Grid::new(5, 2);
        for character in "/tmp/file".chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
        assert!(grid.row(1).soft_wrapped_from_previous());
        grid
    };

    // zsh repaints a continuation row with CR + EL0; the logical line survives every row erase.
    for operation in 0..3 {
        let mut grid = wrapped();
        grid.goto(1, if operation == 1 { 4 } else { 0 });
        match operation {
            0 => grid.erase_line_to_end(),
            1 => grid.erase_line_to_start(),
            _ => grid.erase_line(),
        }
        assert!(grid.row(1).soft_wrapped_from_previous(), "continuation erase {operation}");
    }

    // EL0, EL1 and EL2 that reach the wrapping row's last column revoke the continuation.
    for operation in 0..3 {
        let mut grid = wrapped();
        grid.goto(0, if operation == 1 { 4 } else { 2 });
        match operation {
            0 => grid.erase_line_to_end(),
            1 => grid.erase_line_to_start(),
            _ => grid.erase_line(),
        }
        assert!(!grid.row(1).soft_wrapped_from_previous(), "wrapping-row erase {operation}");
    }

    // EL1 that stops before the last column leaves the wrapping cell, and so the wrap, intact.
    let mut partial = wrapped();
    partial.goto(0, 2);
    partial.erase_line_to_start();
    assert!(partial.row(1).soft_wrapped_from_previous());
}

/// ED1 revokes the cursor row's outgoing wrap only when its partial erase reaches the last column.
#[test]
fn erase_above_revokes_successor_wrap_only_through_last_column() {
    for (cursor_col, wrap_kept) in [(1, true), (3, false)] {
        let mut grid = Grid::new(4, 4);
        grid.set_soft_wrapped_from_previous(2, true);
        grid.goto(1, cursor_col);

        grid.erase_above();

        assert_eq!(grid.row(2).soft_wrapped_from_previous(), wrap_kept, "col={cursor_col}");
    }
}

/// ICH and DCH rewrite a row's last column and ECH through it erases that column, so each revokes
/// the wrap a non-final row passes to the next row; the row keeps its own incoming wrap.
#[test]
fn cell_shifts_and_erases_on_a_wrapping_row_revoke_its_outgoing_wrap() {
    for operation in 0..4 {
        let mut grid = Grid::new(4, 3);
        grid.set_soft_wrapped_from_previous(1, true);
        grid.set_soft_wrapped_from_previous(2, true);
        match operation {
            0 => grid.insert_cells(1, 1, 1),
            1 => grid.delete_cells(1, 1, 1),
            2 => grid.erase_cells(1, 2, 2),
            _ => grid.erase_cells(1, 0, 1),
        }
        assert!(grid.row(1).soft_wrapped_from_previous(), "operation={operation}");
        // Only the ECH that stops before the last column keeps the outgoing wrap.
        assert_eq!(
            grid.row(2).soft_wrapped_from_previous(),
            operation == 3,
            "operation={operation}"
        );
    }
}

// Row 1 spans [a, 中, cont, b, c, d, 界, cont] with real wraps on both sides. Each lead
// owns a separate nonempty combining string, so equal text alone cannot prove a transfer.
fn shift_grid() -> Grid {
    let mut grid = Grid::new(8, 3);
    for character in "12345678a\u{301}中\u{302}b\u{303}c\u{304}d\u{305}界\u{306}Z".chars() {
        grid.put_char_linked(
            character,
            Color::Rgb(1, 2, 3),
            Color::Indexed(4),
            CellFlags::ITALIC,
            Some(HyperlinkId(7)),
        );
    }
    assert!(grid.row(1).storage().is_flat());
    assert!(grid.row(1).soft_wrapped_from_previous());
    assert!(grid.row(2).soft_wrapped_from_previous());
    grid.clear_dirty();
    grid
}

// Expected columns name their original cell or the styled blank used for gaps and torn pairs.
const FILL: usize = 8;

fn check_shift(
    shift: fn(&mut Grid, u16, u16, usize, Cell),
    column: u16,
    count: usize,
    sources: [usize; 8],
) {
    for pin in [true, false] {
        let mut grid = shift_grid();
        let before = grid.row(1).clone();
        let neighbor = grid.row(2).clone();
        let pointers =
            grid.row(1).iter().map(|cell| cell.extras().map(str::as_ptr)).collect::<Vec<_>>();
        let stamp = grid.content_seq();
        let pinned = pin.then(|| grid.freeze_view(None));
        let fill = Cell::plain(' ', Color::Indexed(5), Color::Indexed(6), CellFlags::BOLD);
        shift(&mut grid, 1, column, count, fill.clone());

        let row = grid.row(1);
        assert_eq!(row.len(), sources.len());
        for (dest, source) in sources.into_iter().enumerate() {
            let expected = if source == FILL { &fill } else { &before[source] };
            assert_eq!(&row[dest], expected, "column {dest}");
            // COW may copy a pinned payload. Only an unshared row must keep its original address.
            if !pin && source != FILL && !expected.flags.contains(CellFlags::WIDE_CONT) {
                let extras = row[dest].extras().unwrap();
                assert!(!extras.is_empty());
                assert_eq!(extras.as_ptr(), pointers[source].unwrap(), "{source} -> {dest}");
            }
        }
        assert!(row.soft_wrapped_from_previous());
        assert!(!grid.row(2).soft_wrapped_from_previous());
        assert!(grid.row(2).iter().eq(neighbor.iter()));
        assert!(grid.dirty_rows().eq([1, 2]));
        assert!(grid.visible_rows_changed_since(stamp).eq([1, 2]));
        if let Some(view) = pinned {
            assert_eq!(view.row_at_abs(1), Some(&before));
            assert_eq!(view.row_at_abs(2), Some(&neighbor));
            assert_eq!(view.dirty_rows().count(), 0);
        }
    }
}

/// ICH moves intact pairs and rich leads, repairing both a split at the gap and a clipped margin.
#[test]
fn shift_payload_insert_preserves_survivors() {
    check_shift(Grid::insert_cells_with, 0, 2, [FILL, FILL, 0, 1, 2, 3, 4, 5]);
    check_shift(Grid::insert_cells_with, 2, 1, [0, FILL, FILL, FILL, 3, 4, 5, FILL]);
    check_shift(Grid::insert_cells_with, 7, usize::MAX, [0, 1, 2, 3, 4, 5, FILL, FILL]);
}

/// DCH expands either cut through a pair and clamps oversized deletions to the row.
#[test]
fn shift_payload_delete_preserves_survivors() {
    check_shift(Grid::delete_cells_with, 2, 1, [0, 3, 4, 5, 6, 7, FILL, FILL]);
    check_shift(Grid::delete_cells_with, 0, 2, [3, 4, 5, 6, 7, FILL, FILL, FILL]);
    check_shift(Grid::delete_cells_with, 4, usize::MAX, [0, 1, 2, 3, FILL, FILL, FILL, FILL]);
}

/// Empty or off-grid shifts leave the cells, wrap boundaries and change tracking untouched.
#[test]
fn shift_payload_no_op_preserves_rows_and_dirt() {
    for shift in [Grid::insert_cells_with, Grid::delete_cells_with] {
        let mut grid = shift_grid();
        let before = grid.freeze_view(None);
        for (row, column, count) in [(1, 2, 0), (1, 8, 1), (3, 0, 1)] {
            shift(&mut grid, row, column, count, Cell::default());
            assert_eq!(grid.revision(), before.revision());
            assert_eq!(grid.content_seq(), before.content_seq());
            assert_eq!(grid.dirty_rows().count(), 0);
            for index in 0..3 {
                assert_eq!(Some(grid.row(index)), before.row_at_abs(u64::from(index)));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Trimmed history rows and the eject path
// ---------------------------------------------------------------------------

/// A span grows to the whole of each pair it cuts and by nothing else, whatever the row knows about its
/// cells: a row that remembers its blank end answers like one that has to read every column.
#[test]
fn a_span_grows_to_whole_wide_characters_only() {
    let plain = |grid: &mut Grid, character| {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    };
    for text in [
        "",
        "plain",
        "\u{4e2d}",
        "a\u{4e2d}\u{6587}b",
        "fifteen columns\u{4e2d}",
        "\u{4e2d}".repeat(20).as_str(),
    ] {
        for column in [0, 13, 15, 30] {
            let mut grid = Grid::new(40, 2);
            grid.goto(0, column);
            text.chars().for_each(|character| plain(&mut grid, character));
            let mut forgetful = Grid::new(40, 2);
            forgetful.goto(0, column);
            text.chars().for_each(|character| plain(&mut forgetful, character));
            let _ = forgetful.visible[0].edit().as_vec_mut();
            let flags: Vec<CellFlags> = grid.row(0).iter().map(|cell| cell.flags).collect();
            for start in 0..40 {
                for width in 1..=40 - start {
                    let end = start + width;
                    let low = start - usize::from(flags[start].contains(CellFlags::WIDE_CONT));
                    let high = end + usize::from(flags[end - 1].contains(CellFlags::WIDE));
                    let context = format!("{text:?} at {column}, columns {start} to {end}");
                    assert_eq!(grid.wide_expanded_range(0, start, width), (low, high), "{context}");
                    let read = forgetful.wide_expanded_range(0, start, width);
                    assert_eq!(read, (low, high), "{context}, every column read");
                }
                assert_eq!(grid.wide_expanded_range(0, start, 0), (start, start));
            }
        }
    }
}
