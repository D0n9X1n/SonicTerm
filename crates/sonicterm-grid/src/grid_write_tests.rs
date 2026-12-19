use super::*;
use crate::grid::grid_test_support::*;

#[test]
fn overwriting_wide_lead_clears_continuation() {
    let mut grid = Grid::new(10, 1);
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());

    grid.goto(0, 0);
    grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());

    assert_eq!(grid.row(0)[0].ch, 'a');
    assert!(!grid.row(0)[0].flags.contains(CellFlags::WIDE));
    assert_eq!(grid.row(0)[1].ch, ' ');
    assert!(!grid.row(0)[1].flags.contains(CellFlags::WIDE_CONT));
}

#[test]
fn overwriting_wide_continuation_clears_lead() {
    let mut grid = Grid::new(10, 1);
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());

    grid.backspace();
    grid.put_char(' ', Color::Default, Color::Default, CellFlags::empty());

    assert_eq!(grid.row(0)[0].ch, ' ');
    assert!(!grid.row(0)[0].flags.contains(CellFlags::WIDE));
    assert_eq!(grid.row(0)[1].ch, ' ');
    assert!(!grid.row(0)[1].flags.contains(CellFlags::WIDE_CONT));
}

#[test]
fn rare_attrs_survive_wide_cell_fill_cleanup() {
    let mut grid = Grid::new(4, 1);
    grid.put_char('中', Color::Rgb(1, 2, 3), Color::Rgb(4, 5, 6), CellFlags::UNDERLINE);
    grid.goto(0, 1);
    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());

    assert_eq!(text(&grid, 0), " x  ");
    assert!(!grid.row(0)[0].flags.contains(CellFlags::WIDE));
    assert!(!grid.row(0)[1].flags.contains(CellFlags::WIDE_CONT));
}

/// A plain overwrite on a continuation must discard the linked lead's entire grapheme.
#[test]
fn plain_wide_repair_drops_the_link_and_combining_mark() {
    let mut grid = Grid::new(4, 1);
    grid.put_char_linked(
        '中',
        Color::Default,
        Color::Default,
        CellFlags::BOLD,
        Some(HyperlinkId(7)),
    );
    grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
    assert_eq!(grid.row(0)[0].extras(), Some("\u{0301}"));
    assert!(grid.row(0)[0].hyperlink().is_some());
    grid.goto(0, 1);
    grid.put_char('X', Color::Default, Color::Default, CellFlags::empty());
    assert_eq!(grid.row(0)[0], Cell::default());
    assert_eq!(grid.row(0)[1].ch, 'X');
    assert_eq!(grid.row(0).fat_attribute_bytes(), 0);
}

/// Replace the middle two columns of adjacent wide pairs, or either half of just one
/// pair. Only the exposed halves become styled spaces; the pinned frame keeps both pairs.
#[test]
fn styled_wide_repairs_preserve_neighbors_pinned_cells_and_wrap_stamps() {
    // The right pair ends at the margin. A write to its lead revokes the successor's
    // wrap even when only the repair, not the new glyph, reaches the final column.
    for (column, glyph, expected, repairs, reaches_margin) in [
        (3, '語', "ab 語  ", 2..6, true),
        (2, 'X', "abX 界 ", 2..4, false),
        (3, 'X', "ab X界 ", 2..4, false),
        (4, 'X', "ab中 X ", 4..6, true),
        (5, 'X', "ab中  X", 4..6, true),
    ] {
        let mut grid = Grid::new(6, 3);
        // Actual wraps on both sides of row 1 distinguish incoming and outgoing provenance.
        for character in "123456ab中界Z".chars() {
            grid.put_char_linked(
                character,
                Color::Default,
                Color::Indexed(7),
                CellFlags::ITALIC,
                Some(HyperlinkId(11)),
            );
        }
        grid.goto(1, column);
        grid.clear_dirty();
        let original = grid.row(1).clone();
        let pinned = grid.freeze_view(None);
        assert_eq!(text(&grid, 1), "ab中 界 ");
        assert!(original.soft_wrapped_from_previous());
        assert!(pinned.row_at_abs(2).unwrap().soft_wrapped_from_previous());
        let flags = CellFlags::BOLD | CellFlags::UNDERLINE;
        let ink = Color::Rgb(9, 8, 7);
        grid.put_char_styled(
            glyph,
            Color::Indexed(3),
            Color::Indexed(4),
            flags | CellFlags::WIDE | CellFlags::WIDE_CONT,
            Some(HyperlinkId(22)),
            UnderlineStyle::Dashed,
            Some(ink),
        );

        assert_eq!(text(&grid, 1), expected, "column={column}, glyph={glyph}");
        let wide = glyph == '語';
        let end = column + if wide { 2 } else { 1 };
        assert_eq!((grid.cursor.row, grid.cursor.col), (1, end));
        assert_eq!(grid.pending_wrap(), end == grid.cols);
        for (index, cell) in grid.row(1).iter().enumerate() {
            if !repairs.contains(&index) {
                assert_eq!(cell, &original[index], "unrelated cell {index}");
                continue;
            }
            let width_flags = match index {
                3 if wide => CellFlags::WIDE,
                4 if wide => CellFlags::WIDE_CONT,
                _ => CellFlags::empty(),
            };
            assert_eq!(cell.flags, flags | width_flags, "column {index}");
            assert_eq!((cell.fg, cell.bg), (Color::Indexed(3), Color::Indexed(4)));
            assert_eq!(cell.hyperlink(), Some(HyperlinkId(22)));
            assert_eq!(cell.underline_style(), UnderlineStyle::Dashed);
            assert_eq!(cell.underline_color(), Some(ink));
            assert_eq!(cell.extras(), None);
        }
        assert!(grid.row(1).soft_wrapped_from_previous());
        assert_eq!(grid.row(2).soft_wrapped_from_previous(), !reaches_margin);
        assert_eq!(grid.row(2)[0].ch, 'Z');
        assert_eq!(pinned.row_at_abs(1).unwrap(), &original);
        assert!(pinned.row_at_abs(2).unwrap().soft_wrapped_from_previous());
        assert_eq!(pinned.dirty_rows().count(), 0);

        // A receipt for the captured generation must not clear the write or wrap revocation.
        grid.clear_dirty_through(pinned.dirty_generation());
        let changed: &[usize] = if reaches_margin { &[1, 2] } else { &[1] };
        assert_eq!(dirty_rows_vec(&grid), changed);
        assert!(grid.visible_rows_changed_since(pinned.content_seq()).eq(changed.iter().copied()));
        assert_eq!(grid.dirty_generation(), pinned.dirty_generation() + changed.len() as u64);
        assert_eq!(grid.content_seq(), pinned.content_seq() + changed.len() as u64);
        assert_eq!(grid.revision(), pinned.revision() + 1);
        // The write stamps row 1 first; only revoking the wrap stamps row 2 next.
        for (offset, &row) in changed.iter().enumerate() {
            let advance = offset as u64 + 1;
            assert_eq!(grid.dirty_stamps[row], pinned.dirty_generation() + advance);
            assert_eq!(
                grid.row_content_seq_at_abs(row as u64),
                Some(pinned.content_seq() + advance)
            );
        }
    }
}

#[test]
fn autowrap_off_overwrites_right_edge() {
    let mut grid = Grid::new(4, 1);
    grid.set_autowrap(false);
    for character in "abcdef".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }

    assert_eq!(text(&grid, 0), "abcf");
    assert_eq!(grid.cursor.col, 3);
    assert!(!grid.pending_wrap());
}

#[test]
fn pending_wrap_is_cleared_by_cursor_motion() {
    let mut grid = Grid::new(4, 2);
    for character in "abcd".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    assert!(grid.pending_wrap());

    grid.goto(0, 1);
    grid.put_char('Z', Color::Default, Color::Default, CellFlags::empty());

    assert_eq!(text(&grid, 0), "aZcd");
    assert_eq!(text(&grid, 1), "    ");
}

/// A predecessor edit revokes the successor's wrap only when it changes the predecessor's last column.
#[test]
fn predecessor_last_column_edit_revokes_successor_wrap_provenance() {
    let mut grid = Grid::new(4, 3);
    grid.set_soft_wrapped_from_previous(1, true);

    // An interior edit, such as a shell recoloring its command word, keeps the continuation.
    grid.goto(0, 0);
    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
    assert!(grid.row(1).soft_wrapped_from_previous());

    // Only the last column carries the wrap, as in xterm and WezTerm.
    grid.goto(0, 3);
    grid.put_char('y', Color::Default, Color::Default, CellFlags::empty());
    assert!(!grid.row(1).soft_wrapped_from_previous());
}

/// Start-of-row edits keep the row's incoming wrap; only an arbitrary `row_mut` borrow revokes it.
#[test]
fn start_of_row_mutations_keep_incoming_wrap_provenance() {
    let mut wide = Grid::new(4, 2);
    wide.goto(1, 0);
    wide.put_char('界', Color::Default, Color::Default, CellFlags::empty());
    wide.set_soft_wrapped_from_previous(1, true);
    wide.goto(1, 1);
    wide.put_char('x', Color::Default, Color::Default, CellFlags::empty());
    assert!(wide.row(1).soft_wrapped_from_previous());

    let mut insertion = Grid::new(4, 2);
    insertion.goto(1, 0);
    insertion.put_char('界', Color::Default, Color::Default, CellFlags::empty());
    insertion.set_soft_wrapped_from_previous(1, true);
    insertion.insert_cells(1, 1, 1);
    assert!(insertion.row(1).soft_wrapped_from_previous());

    let mut combining = Grid::new(4, 2);
    combining.goto(1, 0);
    combining.put_char('a', Color::Default, Color::Default, CellFlags::empty());
    combining.set_soft_wrapped_from_previous(1, true);
    combining.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
    assert!(combining.row(1).soft_wrapped_from_previous());

    for operation in [0, 1, 2, 3, 4] {
        let mut grid = Grid::new(4, 2);
        grid.set_soft_wrapped_from_previous(1, true);
        match operation {
            0 => {
                grid.goto(1, 0);
                grid.erase_line_to_start();
            }
            1 => grid.erase_cells(1, 0, 1),
            2 => grid.insert_cells(1, 0, 1),
            3 => grid.delete_cells(1, 0, 1),
            _ => {
                grid.row_mut(1)[0] = Cell::default();
            }
        }
        // `row_mut` hands out arbitrary access, so it alone conservatively revokes the boundary.
        assert_eq!(
            grid.row(1).soft_wrapped_from_previous(),
            operation != 4,
            "operation={operation}"
        );
    }
}

/// Interior edits keep both wrap boundaries; a last-column edit revokes only the outgoing one.
#[test]
fn interior_edit_keeps_wraps_and_last_column_edit_revokes_outgoing() {
    let mut grid = Grid::new(4, 3);
    grid.set_soft_wrapped_from_previous(1, true);
    grid.set_soft_wrapped_from_previous(2, true);

    grid.goto(1, 2);
    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
    assert!(grid.row(1).soft_wrapped_from_previous());
    assert!(grid.row(2).soft_wrapped_from_previous());

    grid.goto(1, 3);
    grid.put_char('y', Color::Default, Color::Default, CellFlags::empty());
    assert!(grid.row(1).soft_wrapped_from_previous());
    assert!(!grid.row(2).soft_wrapped_from_previous());
}

#[test]
fn wide_char_put_dirties_only_its_row() {
    let mut grid = Grid::new(8, 3);
    grid.goto(1, 0);
    grid.clear_dirty();

    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());

    assert_eq!(dirty_rows_vec(&grid), vec![1]);
    assert!(grid.row(1)[0].flags.contains(CellFlags::WIDE));
    assert!(grid.row(1)[1].flags.contains(CellFlags::WIDE_CONT));
}

#[test]
fn zero_width_cluster_bytes_are_bounded_per_cell() {
    let mut grid = Grid::new(8, 1);
    grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
    for _ in 0..1000 {
        grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
    }

    assert!(
        grid.row(0)[0].extras().expect("combining marks retained").len() <= MAX_CELL_EXTRAS_BYTES
    );
}
