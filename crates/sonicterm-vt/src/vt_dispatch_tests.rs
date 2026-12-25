use super::*;
use crate::vt::vt_test_support::*;

/// Erasure retains colors but cannot turn cleared cells into visible underline runs.
#[test]
fn erase_fill_drops_underline_without_resetting_printed_rendition() {
    for erase in ["\x1b[0K", "\x1b[2J", "\x1b[2X", "\x1b[2@", "\x1b[2P"] {
        let mut parser = Parser::new(Grid::new(8, 3));
        parser.advance(b"\x1b[31;44;4:3;58:5:2m");
        parser.advance(erase.as_bytes());
        for cell in parser.grid().row(0).iter() {
            assert!(!cell.flags.contains(CellFlags::UNDERLINE), "{erase:?}");
        }
        let fill_col = if erase == "\x1b[2P" { 7 } else { 0 };
        assert_eq!(parser.grid().row(0)[fill_col].bg, Color::Indexed(4), "{erase:?}");
        parser.advance(b"A B");
        let space = &parser.grid().row(0)[1];
        assert!(space.flags.contains(CellFlags::UNDERLINE));
        assert_eq!(space.underline_style(), UnderlineStyle::Curly);
        assert_eq!(space.underline_color(), Some(Color::Indexed(2)));
    }
    let mut parser = Parser::new(Grid::new(8, 2));
    parser.advance(b"\x1b[44;4m\x1b[2;1H\n");
    assert!(parser.grid().row(1).iter().all(|cell| !cell.flags.contains(CellFlags::UNDERLINE)));
    assert_eq!(parser.grid().row(1)[0].bg, Color::Indexed(4));
}

#[test]
fn ed3_removes_history_without_erasing_live_rows_or_cursor() {
    // Saved-history erasure must preserve live content, cursor state, and future history capacity.
    let mut parser = Parser::new(Grid::new(4, 2));
    parser.grid_mut().set_scrollback_limit(17);
    parser.advance(b"old\r\nkeep\r\nlive");
    assert_eq!(parser.grid().scrollback_len(), 1);
    let cursor = parser.grid().cursor;
    let sequence = parser.grid().content_seq();
    let revision = parser.grid().revision();
    let evicted = parser.grid().scrollback_evicted();
    parser.grid_mut().clear_dirty();

    parser.advance(b"\x1b[3J");

    assert_eq!(parser.grid().scrollback_len(), 0);
    assert_eq!(row_text(&parser, 0), "keep");
    assert_eq!(row_text(&parser, 1), "live");
    assert_eq!(parser.grid().cursor, cursor);
    assert_eq!(parser.grid().content_seq(), sequence);
    assert_eq!(parser.grid().visible_rows_changed_since(sequence).count(), 0);
    assert_ne!(parser.grid().revision(), revision);
    assert_eq!(parser.grid().dirty_count(), 2);
    assert_eq!(parser.grid().scrollback_evicted(), evicted + 1);
    parser.advance(b"\r\nnext");
    assert_eq!(parser.grid().scrollback_len(), 1);
}

#[test]
fn ed3_on_empty_primary_or_alternate_is_a_true_noop() {
    // Alternate ED3 cannot erase either its live cells or the hidden primary history.
    let mut parser = Parser::new(Grid::new(4, 2));
    parser.advance(b"live");
    parser.grid_mut().clear_dirty();
    let revision = parser.grid().revision();
    parser.advance(b"\x1b[3J");
    assert_eq!(row_text(&parser, 0), "live");
    assert_eq!(parser.grid().revision(), revision);
    assert_eq!(parser.grid().dirty_count(), 0);
    parser.advance(b"\r\nkeep\r\ntail");
    let history = parser.grid().scrollback_len();
    parser.advance(b"\x1b[?1049hALT");
    parser.grid_mut().clear_dirty();
    let alternate_revision = parser.grid().revision();
    parser.advance(b"\x1b[3J");
    assert_eq!(row_text(&parser, 0), "ALT ");
    assert_eq!(parser.grid().revision(), alternate_revision);
    assert_eq!(parser.grid().dirty_count(), 0);
    parser.advance(b"\x1b[?1049l");
    assert_eq!(parser.grid().scrollback_len(), history);
    assert_eq!(row_text(&parser, 0), "keep");
    assert_eq!(row_text(&parser, 1), "tail");
}

#[test]
fn ed3_preserves_rendition_margins_and_history_limit() {
    // Erasing history is not a terminal reset, a visible erase, or a temporary history-limit change.
    let mut parser = Parser::new(Grid::new(4, 3));
    parser.grid_mut().set_scrollback_limit(7);
    parser.advance(b"old\r\nkeep\r\nlive\r\ntail\x1b[2;3r\x1b[31;44m\x1b[3;2H");
    assert_eq!(parser.grid().scrollback_len(), 1);
    parser.advance(b"\x1b[3JX\n");
    assert_eq!(parser.grid().scrollback_len(), 0);
    assert_eq!(row_text(&parser, 0), "keep");
    assert_eq!(row_text(&parser, 1), "tXil");
    assert_eq!(parser.grid().row(1)[1].fg, Color::Indexed(1));
    assert_eq!(parser.grid().row(1)[1].bg, Color::Indexed(4));
    assert_eq!(parser.grid().row(2)[0].bg, Color::Indexed(4));
    parser.advance(b"\x1b[r\x1b[3;1H");
    for _ in 0..9 {
        parser.advance(b"\r\nnext");
    }
    assert_eq!(parser.grid().scrollback_len(), 7);
}

#[test]
fn visible_erase_modes_preserve_saved_history() {
    // ED0/1/2 retain their inclusive visible ranges and BCE without consuming history as ED3 does.
    for (mode, rows) in [
        (0, ["aaaa", "b   ", "    "]),
        (1, ["    ", "  bb", "cccc"]),
        (2, ["    ", "    ", "    "]),
    ] {
        let mut parser = Parser::new(Grid::new(4, 3));
        parser.advance(b"old\r\naaaa\r\nbbbb\r\ncccc\x1b[2;2H\x1b[44m");
        let cursor = parser.grid().cursor;
        let evicted = parser.grid().scrollback_evicted();
        parser.advance(format!("\x1b[{mode}J").as_bytes());
        for (row, expected) in rows.iter().enumerate() {
            assert_eq!(row_text(&parser, row as u16), *expected);
        }
        assert_eq!(parser.grid().row(1)[1].bg, Color::Indexed(4));
        assert_eq!(parser.grid().scrollback_len(), 1);
        assert_eq!(parser.grid().scrollback_row(0).unwrap()[0].ch, 'o');
        assert_eq!(parser.grid().scrollback_evicted(), evicted);
        assert_eq!(parser.grid().cursor, cursor);
    }
}

#[test]
fn dsr_reports_physical_column_without_consuming_delayed_wrap() {
    // Querying an insertion sentinel is observational; a following graphic still wraps.
    for (width, text) in [(4, "abc"), (4, "abcd"), (4, "ab中"), (1, "x")] {
        let (tx, rx) = crossbeam_channel::bounded(4);
        let mut parser = Parser::new_with_reply(Grid::new(width, 2), tx);
        parser.advance(text.as_bytes());
        let pending = parser.grid().pending_wrap();
        let cursor = parser.grid().cursor;
        for _ in 0..2 {
            parser.advance(b"\x1b[6n");
            assert_eq!(rx.try_recv().unwrap(), format!("\x1b[1;{width}R").into_bytes());
            assert_eq!(parser.grid().cursor, cursor);
            assert_eq!(parser.grid().pending_wrap(), pending);
        }
        parser.advance(b"Z");
        assert_eq!(parser.grid().cursor.row, u16::from(pending));
        if pending {
            assert_eq!(parser.grid().row(1)[0].ch, 'Z');
        }
    }
}

#[test]
fn dsr_observes_autowrap_off_and_normal_cursor_motion() {
    // Physical position replies remain bounded after clipped output and ordinary cursor movement.
    for width in [1, 4] {
        let (tx, rx) = crossbeam_channel::bounded(4);
        let mut parser = Parser::new_with_reply(Grid::new(width, 2), tx);
        parser.advance(b"\x1b[?7labcdef\x1b[6n");
        assert_eq!(rx.try_recv().unwrap(), format!("\x1b[1;{width}R").into_bytes());
        assert!(!parser.grid().pending_wrap());
        parser.advance(b"\x1b[2;1H\x1b[6n");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[2;1R");
        parser.advance(b"\x1b[999G\x1b[6n");
        assert_eq!(rx.try_recv().unwrap(), format!("\x1b[2;{width}R").into_bytes());
    }
}

#[test]
fn shell_redraw_of_a_wrapped_line_keeps_its_soft_wrap() {
    // zsh wraps by writing the next character, repaints the continuation row with CR + EL0,
    // then recolors the command word on the row above; the line must stay one logical line.
    let mut parser = Parser::new(Grid::new(10, 3));
    parser.advance(b"echo ~/.cla");
    assert!(parser.grid().row(1).soft_wrapped_from_previous());
    parser.advance(b"\r\x1b[Kaude.json");
    parser.advance(b"\x1b[A\x1b[9D\x1b[34mecho\x1b[39m\x1b[1B");
    assert!(parser.grid().row(1).soft_wrapped_from_previous());

    // Rewriting the wrapping row's last column is what ends the continuation.
    parser.advance(b"\x1b[1;10Hx");
    assert!(!parser.grid().row(1).soft_wrapped_from_previous());
}

#[test]
fn hard_advances_cancel_pending_wrap_at_physical_columns() {
    // A hard advance consumes delayed wrap without making the following graphic advance a second row.
    for control in [b"\n".as_slice(), b"\x0b", b"\x0c", b"\x1bD", b"\x1bE"] {
        for start_row in [0, 1] {
            let mut parser = Parser::new(Grid::new(4, 2));
            parser.advance(format!("\x1b[{};1Habcd", start_row + 1).as_bytes());
            assert!(parser.grid().pending_wrap());
            parser.advance(control);
            let col = if control == b"\x1bE" { 0 } else { 3 };
            assert!(!parser.grid().pending_wrap());
            assert_eq!(parser.grid().cursor.col, col, "control={control:?} row={start_row}");
            assert!(!parser.grid().row(1).soft_wrapped_from_previous());
            parser.advance(b"Z");
            assert_eq!(parser.grid().scrollback_len(), start_row);
            assert_eq!(parser.grid().row(1)[col as usize].ch, 'Z');
        }
    }
}

#[test]
fn hard_advances_respect_restricted_margins_and_physical_bottom() {
    // All five controls scroll only at the region bottom and clamp below it without adding history.
    for control in [b"\n".as_slice(), b"\x0b", b"\x0c", b"\x1bD", b"\x1bE"] {
        for row in 0..5 {
            let mut parser = Parser::new(Grid::new(4, 5));
            parser.advance(b"\x1b[1;1HAaaa\x1b[2;1HBbbb\x1b[3;1HCccc\x1b[4;1HDddd\x1b[5;1HEeee");
            parser.advance(b"\x1b[2;4r");
            parser.advance(format!("\x1b[{};2H", row + 1).as_bytes());
            parser.advance(control);
            let expected_rows = if row == 3 {
                ["Aaaa", "Cccc", "Dddd", "    ", "Eeee"]
            } else {
                ["Aaaa", "Bbbb", "Cccc", "Dddd", "Eeee"]
            };
            for (index, expected) in expected_rows.iter().enumerate() {
                assert_eq!(
                    row_text(&parser, index as u16),
                    *expected,
                    "control={control:?} row={row}"
                );
            }
            assert_eq!(parser.grid().scrollback_len(), 0, "control={control:?} row={row}");
            assert_eq!(parser.grid().cursor.row, if row == 3 { 3 } else { (row + 1).min(4) });
            assert_eq!(parser.grid().cursor.col, if control == b"\x1bE" { 0 } else { 1 });
        }
    }
}

#[test]
fn hard_advance_fullscreen_fill_and_column_policies_stay_distinct() {
    // LF/VT/FF use BCE while IND/NEL retain default fill; only NEL performs carriage return.
    for control in [b"\n".as_slice(), b"\x0b", b"\x0c", b"\x1bD", b"\x1bE"] {
        let mut parser = Parser::new(Grid::new(4, 2));
        parser.advance(b"top\x1b[2;2H\x1b[41m");
        parser.advance(control);
        assert_eq!(parser.grid().scrollback_len(), 1);
        assert_eq!(parser.grid().cursor.row, 1);
        assert_eq!(parser.grid().cursor.col, if control == b"\x1bE" { 0 } else { 1 });
        let background = if control.len() == 1 { Color::Indexed(1) } else { Color::Default };
        assert_eq!(parser.grid().row(1)[0].bg, background);
    }
}

#[test]
fn ris_resets_and_clears_screen() {
    let mut parser = Parser::new(Grid::new(8, 3));
    parser.advance(b"old text\nmore");

    parser.advance(b"\x1bc");

    assert_eq!(parser.grid().cursor.row, 0);
    assert_eq!(parser.grid().cursor.col, 0);
    assert_eq!(row_text(&parser, 0), "        ");
    assert_eq!(row_text(&parser, 1), "        ");
    assert_eq!(row_text(&parser, 2), "        ");
}

#[test]
fn ris_leaves_alt_screen_on_primary_blank() {
    let mut parser = Parser::new(Grid::new(8, 3));
    parser.advance(b"primary");
    parser.advance(b"\x1b[?1049h");
    parser.advance(b"alt");

    parser.advance(b"\x1bc");

    assert!(!parser.grid().is_alt());
    assert_eq!(parser.grid().cursor.row, 0);
    assert_eq!(parser.grid().cursor.col, 0);
    assert_eq!(row_text(&parser, 0), "        ");
}

#[test]
fn csi_g_moves_to_absolute_column() {
    let mut parser = Parser::new(Grid::new(8, 2));

    parser.advance(b"\x1b[5GZ");

    assert_eq!(parser.grid().cursor.row, 0);
    assert_eq!(parser.grid().cursor.col, 5);
    assert_eq!(row_text(&parser, 0), "    Z   ");
}

#[test]
fn bs_space_after_wide_char_clears_both_cells() {
    let mut parser = Parser::new(Grid::new(8, 2));

    parser.advance("中".as_bytes());
    parser.advance(b"\x08 ");

    let row = parser.grid().row(0);
    assert_eq!(row[0].ch, ' ');
    assert!(!row[0].flags.contains(CellFlags::WIDE));
    assert_eq!(row[1].ch, ' ');
    assert!(!row[1].flags.contains(CellFlags::WIDE_CONT));
    assert_eq!(parser.grid().cursor.col, 2);
}

#[test]
fn dec_save_restore_survives_scroll_region_reset() {
    let mut parser = Parser::new(Grid::new(12, 4));
    parser.advance(b"\x1b[4;7H");

    parser.advance(b"\x1b7\x1b[r\x1b8");

    assert_eq!(parser.grid().cursor.row, 3);
    assert_eq!(parser.grid().cursor.col, 6);
}

#[test]
fn ich_insert_before_yields_full_line_in_one_pass() {
    // Model the ZLE insert-before pattern with ICH (CSI @): type "11", home
    // the cursor, open two blank cells, then print "0." into them.
    let mut parser = Parser::new(Grid::new(8, 1));
    parser.advance(b"11"); // "11      ", cursor col 2
    parser.advance(b"\x1b[G"); // CHA → col 0
    parser.advance(b"\x1b[2@"); // ICH 2 → "  11"
    parser.advance(b"0."); // print → "0.11", cursor col 2
                           // The trailing '1' must be present immediately — no extra keystroke.
    assert_eq!(row_text(&parser, 0), "0.11    ");
}

#[test]
fn ich_re_dirties_row_so_trailing_cell_repaints_same_frame() {
    // After a frame has been consumed (clear_dirty), an insert-before edit
    // must re-dirty the row so the shifted-in trailing cells repaint in the
    // SAME frame. If ICH failed to dirty, the shifted cells would only show
    // after a later mutation — exactly the reported bug.
    let mut parser = Parser::new(Grid::new(8, 1));
    parser.advance(b"0.1");
    parser.advance(b"\x1b[G"); // home (goto dirties the row)…
    parser.grid_mut().clear_dirty(); // …so clear AFTER positioning to isolate ICH
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");
    parser.advance(b"\x1b[2@"); // ICH 2 at col 0
    assert!(parser.grid().is_row_dirty(0), "ICH-edited row must be dirty");
    assert_eq!(row_text(&parser, 0), "  0.1   ");
}

// --- Same-frame dirty propagation ------------------------------------------
//
// Each test clears prior damage (`clear_dirty`, modelling a consumed frame),
// performs exactly ONE mutation, then asserts the exact set of rows marked
// dirty BEFORE the renderer would consume the frame. This pins the VT/grid
// data layer so a scroll/erase/insert marks every row it visually changed in
// the SAME pass — no row can go stale until "the next keystroke".

/// Row indices currently marked dirty, ascending.
fn dirty_rows_vec(parser: &Parser) -> Vec<usize> {
    parser.grid().dirty_rows().collect()
}

#[test]
fn alt_screen_entry_dirties_every_row_same_frame() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"hi");
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[?1049h"); // enter alt screen

    assert!(parser.grid().is_alt());
    assert_eq!(dirty_rows_vec(&parser), vec![0, 1, 2, 3], "alt entry repaints the whole screen");
}

#[test]
fn alt_screen_exit_dirties_every_row_same_frame() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"\x1b[?1049h");
    parser.advance(b"alt");
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[?1049l"); // leave alt screen

    assert!(!parser.grid().is_alt());
    assert_eq!(dirty_rows_vec(&parser), vec![0, 1, 2, 3], "alt exit repaints the restored screen");
}

#[test]
fn decstbm_linefeed_at_bottom_margin_dirties_only_the_region() {
    // DECSTBM rows 2..5 (0-based 1..4). LF at the bottom margin scrolls the
    // region up; rows outside [1,4] must stay clean.
    let mut parser = Parser::new(Grid::new(8, 6));
    parser.advance(b"\x1b[2;5r"); // set margins; cursor -> home
    parser.advance(b"\x1b[5;1H"); // cursor to row 5 (0-based 4) = bottom margin
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\n"); // LF at bottom margin -> scroll region up

    assert_eq!(
        dirty_rows_vec(&parser),
        vec![1, 2, 3, 4],
        "LF at the bottom margin dirties only the DECSTBM region"
    );
}

/// IND and NEL below a DECSTBM region clamp at the screen edge without scrolling the full grid.
#[test]
fn index_controls_below_scroll_region_do_not_scroll_screen() {
    for control in [b"\x1bD".as_slice(), b"\x1bE"] {
        let mut parser = Parser::new(Grid::new(4, 4));
        parser.advance(b"1111\r\n2222\r\n3333\r\n4444");
        parser.advance(b"\x1b[2;3r\x1b[4;4H");
        let before = (0..4)
            .map(|row| parser.grid().row(row).iter().map(|cell| cell.ch).collect::<String>())
            .collect::<Vec<_>>();
        let history = parser.grid().scrollback_len();

        parser.advance(control);

        let after = (0..4)
            .map(|row| parser.grid().row(row).iter().map(|cell| cell.ch).collect::<String>())
            .collect::<Vec<_>>();
        assert_eq!(after, before, "control={control:?}");
        assert_eq!(parser.grid().scrollback_len(), history, "control={control:?}");
        assert_eq!(parser.grid().cursor.row, 3, "control={control:?}");
    }
}

#[test]
fn decstbm_reverse_index_at_top_margin_dirties_only_the_region() {
    // RI at the top margin scrolls the region down; rows outside stay clean.
    let mut parser = Parser::new(Grid::new(8, 6));
    parser.advance(b"\x1b[2;5r"); // margins rows 1..4; cursor -> home
    parser.advance(b"\x1b[2;1H"); // cursor to row 2 (0-based 1) = top margin
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1bM"); // RI at top margin -> scroll region down

    assert_eq!(
        dirty_rows_vec(&parser),
        vec![1, 2, 3, 4],
        "RI at the top margin dirties only the DECSTBM region"
    );
}

#[test]
fn insert_line_dirties_cursor_row_through_bottom_margin() {
    let mut parser = Parser::new(Grid::new(8, 6));
    parser.advance(b"\x1b[3;1H"); // cursor to row 3 (0-based 2)
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[2L"); // IL 2

    assert_eq!(
        dirty_rows_vec(&parser),
        vec![2, 3, 4, 5],
        "IL dirties the cursor row through the bottom of the region"
    );
}

#[test]
fn delete_line_dirties_cursor_row_through_bottom_margin() {
    let mut parser = Parser::new(Grid::new(8, 6));
    parser.advance(b"\x1b[3;1H"); // cursor to row 3 (0-based 2)
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[2M"); // DL 2

    assert_eq!(
        dirty_rows_vec(&parser),
        vec![2, 3, 4, 5],
        "DL dirties the cursor row through the bottom of the region"
    );
}

#[test]
fn reverse_index_off_the_top_margin_dirties_source_and_destination() {
    // With no DECSTBM the top margin is row 0; RI below it just moves the
    // cursor up one row and must dirty both the row it left and the row it
    // entered (so the cursor quad tracks in the same frame).
    let mut parser = Parser::new(Grid::new(8, 6));
    parser.advance(b"\x1b[4;1H"); // cursor to row 4 (0-based 3)
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1bM"); // RI -> move up to row 2

    assert_eq!(
        dirty_rows_vec(&parser),
        vec![2, 3],
        "RI off the top margin dirties both the source and destination rows"
    );
}

#[test]
fn scroll_up_full_region_dirties_every_row() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"x");
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[2S"); // SU 2 over the full (default) region

    assert_eq!(dirty_rows_vec(&parser), vec![0, 1, 2, 3], "full-region SU dirties every row");
}

#[test]
fn scroll_down_full_region_dirties_every_row() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"x");
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[2T"); // SD 2 over the full (default) region

    assert_eq!(dirty_rows_vec(&parser), vec![0, 1, 2, 3], "full-region SD dirties every row");
}

#[test]
fn erase_below_dirties_cursor_row_through_screen_bottom() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"\x1b[2;1H"); // cursor to row 2 (0-based 1)
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[0J"); // ED 0 (erase below)

    assert_eq!(
        dirty_rows_vec(&parser),
        vec![1, 2, 3],
        "ED-below dirties the cursor row through the screen bottom"
    );
}

#[test]
fn erase_screen_dirties_every_row() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"\x1b[2;1H");
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[2J"); // ED 2 (erase whole screen)

    assert_eq!(dirty_rows_vec(&parser), vec![0, 1, 2, 3], "ED-all dirties every row");
}

#[test]
fn erase_line_dirties_only_the_cursor_row() {
    let mut parser = Parser::new(Grid::new(8, 4));
    parser.advance(b"\x1b[2;1H"); // cursor to row 1
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance(b"\x1b[2K"); // EL 2 (erase whole line)

    assert_eq!(dirty_rows_vec(&parser), vec![1], "EL dirties only the cursor row");
}

#[test]
fn wide_char_edit_dirties_only_its_row_same_frame() {
    let mut parser = Parser::new(Grid::new(8, 3));
    parser.advance(b"\x1b[2;1H"); // cursor to row 1
    parser.grid_mut().clear_dirty();
    assert_eq!(parser.grid().dirty_count(), 0, "precondition: clean frame");

    parser.advance("中".as_bytes()); // wide glyph occupies cols 0-1 of row 1

    assert_eq!(dirty_rows_vec(&parser), vec![1], "a wide-cell edit dirties only its row");
    let row = parser.grid().row(1);
    assert!(row[0].flags.contains(CellFlags::WIDE), "lead cell is WIDE");
    assert!(row[1].flags.contains(CellFlags::WIDE_CONT), "trailing cell is WIDE_CONT");
}

/// A shell's OSC 133 A, B, C and D;3 record where input began, where output began and the exit
/// code, so the last completed command spans exactly the command's output; a repeated C keeps
/// the first row.
#[test]
fn osc_133_records_input_and_output_starts() {
    let mut parser = Parser::new(Grid::new(20, 6));
    parser.advance(
        b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;C\x07more\r\n",
    );
    parser.advance(b"\x1b]133;D;3\x07");
    let region = parser.grid().newest_prompt().copied().expect("region");
    assert_eq!(region.input_start, Some((0, 2)), "input begins after the two-cell prompt");
    assert_eq!(region.output_start_row, Some(1), "the second C keeps the first row");
    let span = parser.grid().last_completed_command().expect("completed");
    assert_eq!((span.output_start_row, span.end_row, span.exit_code), (Some(1), Some(3), Some(3)));
}

/// A count larger than the screen stops CUD, CUF and CNL at the last row or column, so the
/// movement can neither panic nor wrap back toward the origin.
#[test]
fn cursor_movement_with_a_huge_count_stops_at_the_screen_edge() {
    for (movement, row, col) in [
        ("\x1b[65535B", 4, 3),
        ("\x1b[65535C", 2, 9),
        ("\x1b[65535E", 4, 0),
        // An omitted or zero count moves by one.
        ("\x1b[B", 3, 3),
        ("\x1b[0C", 2, 4),
        ("\x1b[E", 3, 0),
    ] {
        let mut parser = Parser::new(Grid::new(10, 5));
        parser.advance(b"\x1b[3;4H");
        parser.advance(movement.as_bytes());
        assert_eq!(parser.grid().cursor, Pos { row, col }, "{movement:?}");
        parser.advance(b"!");
        assert_eq!(parser.grid().row(row)[usize::from(col)].ch, '!', "{movement:?}");
    }
    // A cursor already at the edge stays there.
    let mut parser = Parser::new(Grid::new(10, 5));
    parser.advance(b"\x1b[5;10H\x1b[65535B\x1b[65535C");
    assert_eq!(parser.grid().cursor, Pos { row: 4, col: 9 });
}

/// Autowrap below the scroll region rewrites the last row in place: the region, the other rows and
/// the history stay as they were, for narrow and wide characters alike.
#[test]
fn autowrap_on_the_last_row_below_a_region_leaves_other_rows_alone() {
    for (printed, last_row) in [("abcdef", "efcd"), ("ab\u{4f60}\u{597d}", "\u{597d} \u{4f60} ")] {
        let mut parser = Parser::new(Grid::new(4, 10));
        for row in 1..=9 {
            parser.advance(format!("\x1b[{row};1Hr{row}").as_bytes());
        }
        parser.advance(b"\x1b[1;5r\x1b[10;1H");
        let scrolled = parser.grid().lines_scrolled();
        parser.advance(printed.as_bytes());
        for row in 1..=9u16 {
            assert_eq!(row_text(&parser, row - 1), format!("r{row}  "), "{printed:?}");
        }
        assert_eq!(parser.grid().cursor.row, 9, "{printed:?}");
        assert_eq!(row_text(&parser, 9), last_row, "{printed:?}");
        assert_eq!(parser.grid().scrollback_len(), 0, "{printed:?}");
        assert_eq!(parser.grid().lines_scrolled(), scrolled, "{printed:?}");
        // The row continues nothing above it, so its text is not joined to row 9's.
        assert!(!parser.grid().row(9).soft_wrapped_from_previous(), "{printed:?}");
    }
}

/// Text that wraps outside the region, with a row left below it, moves to that row and scrolls
/// nothing: neither the region nor the history changes.
#[test]
fn autowrap_outside_a_region_moves_down_without_scrolling() {
    for (start_row, region) in [(1u16, "\x1b[4;6r"), (7, "\x1b[4;6r")] {
        let mut parser = Parser::new(Grid::new(4, 10));
        for row in 3..=6 {
            parser.advance(format!("\x1b[{row};1Hr{row}").as_bytes());
        }
        parser.advance(format!("{region}\x1b[{start_row};1Habcdef").as_bytes());
        assert_eq!(row_text(&parser, start_row - 1), "abcd");
        assert_eq!(row_text(&parser, start_row), "ef  ");
        assert!(parser.grid().row(start_row).soft_wrapped_from_previous());
        for row in 3..=6u16 {
            assert_eq!(row_text(&parser, row - 1), format!("r{row}  "), "start row {start_row}");
        }
        assert_eq!(parser.grid().scrollback_len(), 0);
        assert_eq!(parser.grid().lines_scrolled(), 0);
        assert_eq!(parser.grid().scrollback_evicted(), 0);
    }
}

/// A sequence whose intermediates name another function, or that overflowed the parser's limits,
/// changes no cell, cursor, mode or reply.
#[test]
fn unsupported_intermediates_and_overflowed_sequences_are_ignored() {
    let too_many_parameters = format!("\x1b[{}A", "1;".repeat(40));
    let sequences = [
        "\x1b#8",
        "\x1b(8",
        "\x1b#c",
        "\x1b(=",
        "\x1b#D",
        "\x1b#M",
        "\x1b#E",
        "\x1b#7",
        "\x1b[2$A",
        "\x1b[2 A",
        "\x1b[2!B",
        "\x1b[2$J",
        "\x1b[!p",
        "\x1b[31$m",
        "\x1b[2;3$r",
        "\x1b[6$n",
        "\x1b[0$c",
        "\x1b[20$h",
        "\x1b[?1$h",
        "\x1b[?25$l",
        "\x1b[?$u",
        "\x1b[>$c",
        "\x1b[>1$u",
        "\x1b[>$q",
        "\x1b[=1$u",
        "\x1b[ $A",
        "\x1b[ $#A",
        "\x1b[ $#q",
        "\x1b #$8",
        too_many_parameters.as_str(),
    ];
    for sequence in sequences {
        let (reply_tx, reply_rx) = crossbeam_channel::unbounded();
        let mut parser = Parser::new_with_reply(Grid::new(8, 4), reply_tx);
        parser.advance(b"text\x1b[1;1H\x1b7\x1b[3;4H");
        let events = parser.advance(sequence.as_bytes());
        assert_eq!(parser.grid().cursor, Pos { row: 2, col: 3 }, "{sequence:?}");
        assert_eq!(row_text(&parser, 0), "text    ", "{sequence:?}");
        assert!(events.is_empty(), "{sequence:?}");
        assert!(reply_rx.try_recv().is_err(), "{sequence:?}");
        assert_eq!(parser.keyboard_modes(), KeyboardModes::default(), "{sequence:?}");
        assert_eq!(parser.kitty_keyboard_flags(), 0, "{sequence:?}");
        // The next characters print normally in the default rendition, and DECRC still finds the
        // position saved before the ignored sequence.
        parser.advance(b"ok\x1b8");
        assert_eq!(parser.grid().row(2)[3].ch, 'o', "{sequence:?}");
        assert_eq!(parser.grid().row(2)[3].fg, Color::Default, "{sequence:?}");
        assert_eq!(parser.grid().cursor, Pos { row: 0, col: 0 }, "{sequence:?}");
        parser.advance(b"\x1b[4;1H\n");
        assert_eq!(parser.grid().scrollback_len(), 1, "no margins were set: {sequence:?}");
    }
}

/// A bottom margin past the screen clamps to the last row; a pair that is still not ordered resets
/// the margins to the full screen. Either way the cursor goes home.
#[test]
fn decstbm_clamps_an_oversized_bottom_margin() {
    for (request, top, bottom) in [
        ("\x1b[3;999r", 2, 9),
        ("\x1b[3;65535r", 2, 9),
        ("\x1b[3r", 2, 9),
        ("\x1b[3;0r", 2, 9),
        ("\x1b[;4r", 0, 3),
        ("\x1b[r", 0, 9),
        ("\x1b[20;999r", 0, 9),
        ("\x1b[10;999r", 0, 9),
        ("\x1b[6;4r", 0, 9),
        ("\x1b[4;4r", 0, 9),
    ] {
        let mut parser = Parser::new(Grid::new(4, 10));
        for row in 1..=10 {
            parser.advance(format!("\x1b[{row};1H{}", row % 10).as_bytes());
        }
        // An older region shows whether the request replaced it.
        parser.advance(b"\x1b[2;3r\x1b[7;2H");
        parser.advance(request.as_bytes());
        assert_eq!(parser.grid().cursor, Pos { row: 0, col: 0 }, "{request:?}");
        parser.advance(b"\x1b[S");
        // Only a scroll of the whole screen sends its top row to history.
        let history_rows = usize::from((top, bottom) == (0, 9));
        assert_eq!(parser.grid().scrollback_len(), history_rows, "{request:?}");
        for row in 0..10u16 {
            let label = if row == bottom {
                ' '
            } else {
                let source = if row >= top && row < bottom { row + 2 } else { row + 1 };
                char::from(b'0' + (source % 10) as u8)
            };
            assert_eq!(parser.grid().row(row)[0].ch, label, "{request:?} row {row}");
        }
    }
    // One row has no ordered pair, so the request must neither underflow nor set margins.
    let mut parser = Parser::new(Grid::new(4, 1));
    parser.advance(b"\x1b[1;999rab");
    assert_eq!(row_text(&parser, 0), "ab  ");
}

/// DECRC and `?1048l` give back every SGR field DECSC or `?1048h` saved, as often as asked.
#[test]
fn saved_cursor_restores_colors_and_text_attributes() {
    for (save, restore) in
        [("\x1b7", "\x1b8"), ("\x1b[?1048h", "\x1b[?1048l"), ("\x1b7", "\x1b[?1048l")]
    {
        for rendition in ["", "\x1b[1;3;7;4:3;38;2;1;2;3;48;5;200;58:5:2m"] {
            let mut parser = Parser::new(Grid::new(12, 3));
            parser.advance(rendition.as_bytes());
            parser.advance(b"S\x1b[2;3H");
            parser.advance(save.as_bytes());
            let saved = parser.grid().row(0)[0].clone();
            for change in ["\x1b[0;31;9m", "\x1b[m", "\x1b[4:2;44m"] {
                parser.advance(change.as_bytes());
                parser.advance(b"\x1b[3;9Hx");
                parser.advance(restore.as_bytes());
                assert_eq!(parser.grid().cursor, Pos { row: 1, col: 2 });
                parser.advance(b"S");
                assert_eq!(parser.grid().row(1)[2], saved, "{save:?} {rendition:?} {change:?}");
            }
        }
    }
}

/// RIS shows a cursor the program hid, in the display facts and through the event the host reads,
/// on either screen; a visible cursor needs no event.
#[test]
fn ris_shows_a_hidden_cursor() {
    for hide in ["\x1b[?25l", "\x1b[?1049h\x1b[?25l", "\x1b[4 q\x1b[?25l"] {
        let mut parser = Parser::new(Grid::new(4, 2));
        parser.advance(hide.as_bytes());
        let events = parser.advance(b"\x1bc");
        assert!(parser.performer.cursor_visible, "{hide:?}");
        let shown =
            events.iter().filter(|event| matches!(event, VtEvent::CursorVisibility(true))).count();
        assert_eq!(shown, 1, "{hide:?}");
        assert!(!parser
            .advance(b"\x1bc")
            .iter()
            .any(|event| matches!(event, VtEvent::CursorVisibility(_))));
    }
}

/// Feed `bytes` to a new `cols` x `rows` parser and return its rows as text and the cursor.
fn screen_after(cols: u16, rows: u16, bytes: &[u8]) -> (Vec<String>, (u16, u16)) {
    let mut parser = Parser::new(Grid::new(cols, rows));
    parser.advance(bytes);
    let grid = parser.grid();
    let text = |row| grid.row(row).iter().map(|cell| cell.ch).collect::<String>();
    ((0..rows).map(text).collect(), (grid.cursor.row, grid.cursor.col))
}

/// After a row is filled exactly, relative moves and cell edits count from its last cell, and the
/// next character is written where they leave the cursor.
#[test]
fn edits_after_a_full_row_start_at_its_last_cell() {
    let cases: [(&[u8], &str); 7] = [
        (b"abcd\x1b[1DZ", "abZd"),
        (b"abcd\x1b[9DZ", "Zbcd"),
        (b"abcd\x08Z", "abZd"),
        (b"abcd\x1b[1XZ", "abcZ"),
        (b"abcd\x1b[1X", "abc "),
        (b"abcd\x1b[1P", "abc "),
        (b"abcd\x1b[1@", "abc "),
    ];
    for (bytes, first_row) in cases {
        let (rows, _) = screen_after(4, 2, bytes);
        assert_eq!(rows, [first_row, "    "], "{:?}", String::from_utf8_lossy(bytes));
    }
}

/// EL 0 and ED 0 after a full row have no cell to erase on it, so its last character stays and the
/// next one still wraps as a continuation. ED 0 erases the rows below.
#[test]
fn erasing_to_the_end_of_a_full_row_keeps_its_last_character_and_the_wrap() {
    for (erase, below) in [("\x1b[K", "Zfgh"), ("\x1b[J", "Z   ")] {
        let mut parser = Parser::new(Grid::new(4, 2));
        parser.advance(b"\x1b[2;1Hefgh\x1b[1;1Habcd");
        parser.advance(erase.as_bytes());
        assert!(parser.grid().pending_wrap(), "{erase:?} kept the delayed wrap");
        parser.advance(b"Z");
        let text = |row| parser.grid().row(row).iter().map(|cell| cell.ch).collect::<String>();
        assert_eq!([text(0), text(1)], ["abcd".to_owned(), below.to_owned()], "{erase:?}");
        assert!(parser.grid().row(1).soft_wrapped_from_previous(), "{erase:?}");
    }
}

/// A wide character in the last two cells is edited whole, so no half of it is left behind.
#[test]
fn edits_after_a_wide_character_fills_the_row_leave_no_half() {
    let (rows, _) = screen_after(4, 2, "ab\u{4e2d}\x1b[1X".as_bytes());
    assert_eq!(rows[0], "ab  ");
    let mut parser = Parser::new(Grid::new(4, 2));
    parser.advance("ab\u{4e2d}\x1b[1DZ".as_bytes());
    let row = parser.grid().row(0);
    assert_eq!(row.iter().map(|cell| cell.ch).collect::<String>(), "abZ ");
    assert!(row.iter().all(|cell| !cell.flags.intersects(CellFlags::WIDE | CellFlags::WIDE_CONT)));
}

/// CUU, CUD, CNL and CPL stop at the scroll region's edge when they start inside it or move toward
/// it, and at the screen edge when they start past that edge. Zero and missing counts move one row.
#[test]
fn relative_vertical_moves_stop_at_the_scroll_region() {
    // Region rows 2 to 5 of 6; each case is a start row, a move and the row it ends on, 1-based.
    let cases = [
        (3, "99A", 2),
        (3, "99B", 5),
        (3, "A", 2),
        (3, "0B", 4),
        (6, "99A", 2),
        (1, "99B", 5),
        (1, "99A", 1),
        (6, "99B", 6),
        (3, "65535B", 5),
        (3, "99F", 2),
        (3, "99E", 5),
        (1, "99F", 1),
        (6, "99E", 6),
    ];
    for (start, motion, end) in cases {
        let bytes = format!("\x1b[2;5r\x1b[{start};3H\x1b[{motion}");
        let (_, cursor) = screen_after(8, 6, bytes.as_bytes());
        // CNL and CPL also return to the first column; the other two keep it.
        let col = if motion.ends_with(['E', 'F']) { 0 } else { 2 };
        assert_eq!(cursor, (end - 1, col), "from row {start} with {motion}");
    }
    let (_, whole_screen) = screen_after(8, 6, b"\x1b[3;1H\x1b[99B");
    assert_eq!(whole_screen, (5, 0), "without margins the screen is the region");
    let (_, absolute) = screen_after(8, 6, b"\x1b[2;5r\x1b[6;1H\x1b[1d");
    assert_eq!(absolute, (0, 0), "VPA ignores the region");
}

/// LNM makes received LF, VT and FF return to the first column, also when they scroll a region and
/// when its sequence arrives in two parts. IND keeps the column and NEL returns in either mode.
#[test]
fn line_feed_new_line_mode_applies_to_received_line_feeds() {
    for control in [b'\n', 0x0b, 0x0c] {
        for (mode, col) in [(b'h', 0), (b'l', 2)] {
            let mut parser = Parser::new(Grid::new(8, 3));
            parser.advance(b"\x1b[1;2r\x1b[2;1H\x1b[20");
            parser.advance(&[mode, b'a', b'b', control, b'X']);
            assert_eq!(parser.grid().row(1)[col].ch, 'X', "{control:#x} {}", mode as char);
            assert_eq!(parser.grid().row(0)[0].ch, 'a', "the region scrolled");
        }
    }
    for (escape, col) in [("\x1bD", 2), ("\x1bE", 0)] {
        let (_, cursor) = screen_after(8, 3, format!("\x1b[20hab{escape}").as_bytes());
        assert_eq!(cursor, (1, col), "{escape:?}");
    }
}
