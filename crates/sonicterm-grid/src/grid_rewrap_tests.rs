//! A resize keeps every character of the primary screen and moves what names one. The seeded test
//! compares the logical lines before and after each step of a random script, whatever rows they are
//! stored in; the others pin one case each.

use super::*;
use crate::hyperlink::HyperlinkId;

/// Print `text`: `\n` ends a line, everything else wraps as program output does.
fn print(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        if character == '\n' {
            grid.carriage_return();
            grid.linefeed();
        } else {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
}

/// Every row, history first, without trailing blanks. A `+` marks a row that continues the one above.
fn rows(grid: &Grid) -> Vec<String> {
    let text = |row: &Line| {
        let mark = if row.soft_wrapped_from_previous() { "+" } else { "" };
        let shown = |cell: &&Cell| !cell.flags.contains(CellFlags::WIDE_CONT);
        let text: String = row.iter().filter(shown).map(|cell| cell.ch).collect();
        format!("{mark}{}", text.trim_end_matches([' ', '\0']))
    };
    grid.scrollback_iter().chain(grid.rows_iter()).map(text).collect()
}

/// The logical lines without their blank ends, and the cursor as a line and an offset in it.
fn lines(grid: &Grid) -> (Vec<Vec<Cell>>, (usize, usize)) {
    let mut lines: Vec<Vec<Cell>> = Vec::new();
    let mut cursor = (0, 0);
    for (index, row) in grid.scrollback_iter().chain(grid.rows_iter()).enumerate() {
        if row.soft_wrapped_from_previous() && !lines.is_empty() {
            let line = lines.last_mut().unwrap();
            if row.wrap_padded() {
                line.pop();
            }
        } else {
            lines.push(Vec::new());
        }
        if index as u64 == grid.cursor_absolute_row() {
            let narrowed = row[0].flags.contains(CellFlags::NARROWED) && grid.cursor.col > 0;
            let col = usize::from(grid.cursor.col) + usize::from(narrowed);
            cursor = (lines.len() - 1, lines.last().unwrap().len() + col);
        }
        // A wide character in a grid of one column stands for its two cells.
        for cell in row.iter() {
            let mut cell = cell.clone();
            let narrowed = cell.flags.contains(CellFlags::NARROWED);
            cell.flags.remove(CellFlags::NARROWED);
            cell.flags.set(CellFlags::WIDE, narrowed || cell.flags.contains(CellFlags::WIDE));
            let second = narrowed.then(|| second_half(&cell));
            lines.last_mut().unwrap().extend([cell].into_iter().chain(second));
        }
    }
    for line in &mut lines {
        let blank = |cell: &Cell| cell.ch == ' ' && !cell.has_fat() && cell.flags.is_empty();
        line.truncate(line.iter().rposition(|cell| !blank(cell)).map_or(0, |last| last + 1));
    }
    while lines.len() > cursor.0 + 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    (lines, cursor)
}

/// Assert what every grid must hold after a resize.
fn assert_sound(grid: &Grid, context: &str) {
    assert_eq!(grid.rows_iter().count(), usize::from(grid.rows), "{context}");
    assert_eq!(grid.row_content_seq.len(), usize::from(grid.rows), "{context}");
    assert!(grid.scrollback.totals_match_rows(), "{context}: history totals drifted");
    assert!(grid.cursor.row < grid.rows, "{context}: {:?}", grid.cursor);
    assert_eq!(grid.pending_wrap(), grid.cursor.col == grid.cols, "{context}");
    let mut previous: Option<&Line> = None;
    for (index, row) in grid.scrollback_iter().chain(grid.rows_iter()).enumerate() {
        assert_eq!(row.len(), usize::from(grid.cols), "{context}: row {index}");
        for column in 0..row.len() {
            let wide = row[column].flags.contains(CellFlags::WIDE);
            let next = row.get(column + 1);
            let follower = next.is_some_and(|next| next.flags.contains(CellFlags::WIDE_CONT));
            assert_eq!(wide, follower, "{context}: row {index} column {column} splits a character");
        }
        if row.wrap_padded() {
            assert!(row.soft_wrapped_from_previous(), "{context}: row {index}");
            if let Some(previous) = previous {
                assert_eq!(previous[previous.len() - 1].ch, ' ', "{context}: row {index}");
            }
        }
        previous = Some(row);
    }
}

/// A narrower screen shows a long line on more rows, and a wider one on fewer again.
#[test]
fn a_long_line_wraps_again_at_each_width() {
    let mut grid = Grid::new(10, 4);
    print(&mut grid, "abcdefghijklm\nno");
    assert_eq!(rows(&grid), ["abcdefghij", "+klm", "no", ""]);
    grid.resize(4, 5);
    assert_eq!(rows(&grid), ["abcd", "+efgh", "+ijkl", "+m", "no"]);
    assert_eq!(grid.cursor, Pos { row: 4, col: 2 });
    grid.resize(20, 5);
    assert_eq!(rows(&grid), ["abcdefghijklm", "no", "", "", ""]);
    assert_eq!(grid.cursor, Pos { row: 1, col: 2 });
}

/// History wraps with the screen, a line that crosses the two included, and none of it is lost.
#[test]
fn history_wraps_with_the_screen() {
    let mut grid = Grid::new(6, 2);
    print(&mut grid, "first\nabcdefghijkl\nlast");
    assert_eq!(rows(&grid), ["first", "abcdef", "+ghijkl", "last"]);
    assert_eq!(grid.scrollback_len(), 2);
    grid.resize(3, 2);
    assert_eq!(rows(&grid), ["fir", "+st", "abc", "+def", "+ghi", "+jkl", "las", "+t"]);
    grid.resize(12, 2);
    assert_eq!(rows(&grid), ["first", "abcdefghijkl", "last"]);
    assert_eq!((grid.scrollback_len(), grid.cursor), (1, Pos { row: 1, col: 4 }));
}

/// A wide character never splits. The column it leaves blank is no part of the line, but a real space
/// there is.
#[test]
fn wide_characters_move_whole_and_leave_no_space_behind() {
    let mut grid = Grid::new(5, 3);
    print(&mut grid, "ab中文字");
    assert_eq!(rows(&grid)[..2], ["ab中", "+文字"]);
    grid.resize(6, 3);
    assert_eq!(rows(&grid)[..2], ["ab中文", "+字"]);
    grid.resize(3, 4);
    assert_eq!(rows(&grid), ["ab", "+中", "+文", "+字"]);
    grid.resize(8, 3);
    assert_eq!(rows(&grid)[0], "ab中文字", "no space where the rows met");
    let mut spaced = Grid::new(4, 3);
    print(&mut spaced, "abc 中");
    spaced.resize(8, 3);
    assert_eq!(rows(&spaced)[0], "abc 中");
    // One column holds one character, whatever its width.
    spaced.resize(1, 7);
    assert_eq!(rows(&spaced).concat(), "a+b+c++中+");
}

/// The column a wide character skips can hold text from before. Only a blank one is left out of the line.
#[test]
fn a_wide_character_that_wraps_past_text_leaves_the_text() {
    let mut grid = Grid::new(30, 4);
    let line = "x".repeat(29) + "Z";
    print(&mut grid, &line);
    grid.goto(0, 29);
    print(&mut grid, "中");
    assert_eq!(rows(&grid)[..2], [line.clone(), "+中".into()]);
    assert!(!grid.row(1).wrap_padded());
    grid.resize(40, 4);
    assert_eq!(rows(&grid)[0], line + "中");
    // The second half of a wide character is not blank either.
    let mut grid = Grid::new(4, 4);
    print(&mut grid, "ab文");
    grid.goto(0, 3);
    print(&mut grid, "中");
    grid.resize(8, 4);
    assert_eq!(rows(&grid)[0], "ab文中");
    // A colored blank is one: a color alone never keeps a column.
    let mut grid = Grid::new(3, 4);
    for character in "ab".chars() {
        grid.put_char(character, Color::Default, Color::Indexed(4), CellFlags::empty());
    }
    grid.row_mut(0)[2].bg = Color::Indexed(4);
    print(&mut grid, "中");
    grid.resize(8, 4);
    assert_eq!(rows(&grid)[0], "ab中");
}

/// A wide character in the one column of a narrow grid takes two again when there is room, wherever it
/// was printed, and so does a narrow character that a mark made wide.
#[test]
fn a_wide_character_leaves_a_grid_of_one_column_whole() {
    let mut grid = Grid::new(3, 4);
    print(&mut grid, "中x\n文");
    let before = lines(&grid);
    grid.resize(1, 5);
    assert_eq!(rows(&grid), ["中", "+x", "文", "+", ""], "the cursor's cell counts as text");
    grid.resize(3, 4);
    assert_eq!(lines(&grid), before);
    assert_sound(&grid, "wide again");
    let mut narrow = Grid::new(1, 4);
    print(&mut narrow, "中");
    assert!(narrow.join_cluster('\u{301}', None, Cell::default()));
    print(&mut narrow, "\n❤");
    assert!(narrow.join_cluster('\u{fe0f}', None, Cell::default()));
    narrow.resize(3, 4);
    for row in 0..2 {
        let flags: Vec<_> = narrow.row(row).iter().map(|cell| cell.flags).collect();
        assert_eq!(flags, [CellFlags::WIDE, CellFlags::WIDE_CONT, CellFlags::empty()], "{row}");
        assert!(narrow.row(row)[0].extras().is_some() && narrow.row(row)[1].extras().is_none());
    }
}

/// History gives up only the rows that no longer fit once the new height has taken its share, however
/// the width changed at the same time.
#[test]
fn a_taller_screen_takes_its_rows_before_history_gives_any_up() {
    for host in [ResizeHost::Pty, ResizeHost::Console] {
        let mut grid = Grid::new(4, 2);
        grid.set_scrollback_limit(1);
        print(&mut grid, "abcd\nx\ny");
        assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (1, 0));
        grid.resize_for(host, 2, 4, &mut []);
        // A console keeps its first row, so both halves of the line are history there.
        let (kept, evicted) = if host == ResizeHost::Pty {
            (vec!["ab", "+cd", "x", "y"], 0)
        } else {
            (vec!["+cd", "x", "y", "", ""], 1)
        };
        assert_eq!(
            (rows(&grid), grid.scrollback_evicted()),
            (kept.iter().map(|row| row.to_string()).collect(), evicted)
        );
        assert_sound(&grid, "taller");
    }
    // Without history the screen still keeps what fits on it.
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(0);
    print(&mut grid, "abcd\ny");
    grid.resize(2, 3);
    assert_eq!(rows(&grid), ["ab", "+cd", "y"]);
}

/// A full wide screen makes half a million rows of one column. The ones no screen can show are not kept
/// waiting, and the emptied slots do not cost history its rows.
#[test]
fn a_very_narrow_screen_reserves_no_more_rows_than_it_shows() {
    let mut grid = Grid::new(MAX_GRID_AXIS, 128);
    grid.set_scrollback_limit(20_000);
    print(&mut grid, &"0123456789abcdef".repeat(usize::from(MAX_GRID_AXIS) * 128 / 16));
    grid.resize(1, 128);
    assert_eq!((grid.scrollback_len(), grid.budget_trimmed_rows()), (20_000, 0));
    assert!(grid.visible.capacity() <= 256, "{}", grid.visible.capacity());
    assert!(grid.row_content_seq.capacity() <= 256, "{}", grid.row_content_seq.capacity());
    let tail: String = rows(&grid)[20_112..].concat();
    assert_eq!(tail, "+0+1+2+3+4+5+6+7+8+9+a+b+c+d+e+f");
    // With the cursor at the top, the rows below the screen are cut and not kept either.
    let mut grid = Grid::new(MAX_GRID_AXIS, 128);
    print(&mut grid, &"0123456789abcdef".repeat(usize::from(MAX_GRID_AXIS) * 128 / 16));
    grid.goto(0, 0);
    grid.resize(1, 128);
    assert_eq!((grid.scrollback_len(), grid.cursor), (0, Pos::default()));
    assert!(grid.visible.capacity() <= 256);
    assert_eq!(rows(&grid)[127], "+f");
}

/// Links, underlines, colors and combining marks stay on their characters.
#[test]
fn a_rewrap_keeps_every_attribute() {
    let mut grid = Grid::new(8, 3);
    for (index, character) in "abcdefghijkl".chars().enumerate() {
        grid.put_char_styled(
            character,
            Color::Indexed(index as u8),
            Color::Rgb(1, 2, index as u8),
            CellFlags::BOLD | CellFlags::UNDERLINE,
            (index % 2 == 0).then_some(HyperlinkId(7)),
            UnderlineStyle::Curly,
            Some(Color::Indexed(9)),
        );
        grid.put_char('\u{301}', Color::Default, Color::Default, CellFlags::empty());
    }
    let before = lines(&grid);
    assert_eq!(before.0[0].len(), 12);
    grid.scroll_up(2);
    for cols in [5, 3, 12, 7] {
        grid.resize(cols, 3);
        assert_eq!(lines(&grid).0[0], before.0[0], "{cols} columns");
    }
}

/// The blank end of a line never makes it wrap, also when it has a color; blanks with a line drawn
/// through them do.
#[test]
fn only_the_blank_end_of_a_line_is_dropped() {
    let mut grid = Grid::new(8, 3);
    let paint = |grid: &mut Grid, background, flags| {
        for character in "ab      ".chars() {
            grid.put_char(character, Color::Default, background, flags);
        }
        grid.carriage_return();
        grid.linefeed();
    };
    paint(&mut grid, Color::Indexed(4), CellFlags::empty());
    paint(&mut grid, Color::Default, CellFlags::UNDERLINE);
    grid.resize(5, 4);
    assert_eq!(rows(&grid), ["ab", "ab", "+", ""]);
    assert_eq!(grid.row(0)[4].bg, Color::Indexed(4));
}

/// The cursor stays behind the character it follows. A row that is full owes its wrap in the same way.
#[test]
fn the_cursor_and_its_pending_wrap_stay_with_the_text() {
    let mut grid = Grid::new(6, 3);
    print(&mut grid, "abcdef");
    assert!(grid.pending_wrap());
    grid.resize(8, 3);
    assert_eq!((grid.cursor, grid.pending_wrap()), (Pos { row: 0, col: 6 }, false));
    grid.resize(3, 3);
    assert_eq!((grid.cursor, grid.pending_wrap()), (Pos { row: 2, col: 0 }, false));
    print(&mut grid, "ghi");
    grid.resize(9, 3);
    assert_eq!((grid.cursor, grid.pending_wrap()), (Pos { row: 0, col: 9 }, true));
    print(&mut grid, "j");
    assert_eq!(rows(&grid), ["abcdefghi", "+j", ""]);
    let mut grid = Grid::new(3, 3);
    print(&mut grid, "abcdefg");
    assert_eq!(rows(&grid), ["abc", "+def", "+g"]);
    grid.goto(0, 1);
    grid.resize(2, 5);
    assert_eq!(rows(&grid), ["ab", "+cd", "+ef", "+g", ""]);
    print(&mut grid, "B");
    assert_eq!(rows(&grid)[0], "aB");
    // A cursor away from the text keeps its distance to it.
    let mut grid = Grid::new(10, 2);
    print(&mut grid, "ab");
    grid.goto(0, 7);
    grid.resize(4, 2);
    assert_eq!((rows(&grid), grid.cursor), (vec!["ab".into(), "+".into()], Pos { row: 1, col: 3 }));
    grid.resize(10, 2);
    assert_eq!((rows(&grid), grid.cursor), (vec!["ab".into(), "".into()], Pos { row: 0, col: 7 }));
}

/// A line whose start left history still wraps, and still says that it is incomplete.
#[test]
fn an_evicted_line_start_leaves_the_rest_marked() {
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(1);
    print(&mut grid, "abcdefghijklmnop");
    assert_eq!(rows(&grid), ["+efgh", "+ijkl", "+mnop"]);
    grid.resize(6, 2);
    assert_eq!(rows(&grid), ["+efghij", "+klmnop"]);
}

/// Prompt marks, the semantic anchor and the pinned run name the same characters afterwards.
#[test]
fn marks_move_with_their_text() {
    let mut grid = Grid::new(10, 4);
    print(&mut grid, "0123456789ABC\n");
    grid.record_prompt_start();
    grid.mark_semantic_prompt(PromptKind::Initial, Some(PromptOptions::default()));
    print(&mut grid, "ps> ");
    grid.record_input_start();
    let seq = grid.newest_prompt().unwrap().seq;
    assert!(grid.pin_run(seq));
    print(&mut grid, "command\n");
    grid.record_output_start();
    grid.mark_semantic_output();
    print(&mut grid, "output 12345\n");
    grid.record_prompt_end(Some(0));
    let marked = |grid: &Grid| {
        let prompt = *grid.newest_prompt().unwrap();
        let from = |row: u64, col: u16| {
            let row = grid.row_at_abs(row).unwrap();
            row.iter().skip(usize::from(col)).take(1).map(|cell| cell.ch).collect::<String>()
        };
        let run = grid.pinned_run().unwrap();
        assert_eq!(run.output_start.and_then(|row| grid.resolve_row(row)), prompt.output_start_row);
        assert_eq!(run.end.and_then(|row| grid.resolve_row(row)), prompt.end_row);
        let input = prompt.input_start.unwrap();
        [
            from(prompt.start_row.unwrap(), 0),
            from(grid.semantic().anchor.unwrap(), 0),
            from(input.0, input.1),
            from(prompt.output_start_row.unwrap(), prompt.output_start_col),
        ]
    };
    let text = ["p", "p", "c", "o"];
    assert_eq!(marked(&grid), text);
    for (cols, rows) in [(30, 4), (7, 4), (3, 2), (10, 9)] {
        grid.resize(cols, rows);
        assert_eq!(marked(&grid), text, "{cols}x{rows}");
    }
}

/// The primary screen below a full-screen program wraps too, with the run pinned on it, and the
/// alternate screen is clipped.
#[test]
fn the_saved_primary_wraps_below_the_alternate_screen() {
    let mut grid = Grid::new(8, 3);
    grid.record_prompt_start();
    assert!(grid.pin_run(grid.newest_prompt().unwrap().seq));
    print(&mut grid, "abcdefghijkl\n");
    grid.record_output_start();
    print(&mut grid, "x");
    grid.enter_alt_screen();
    print(&mut grid, "ABCDEFGH");
    grid.resize(4, 3);
    assert_eq!(rows(&grid), ["ABCD", "", ""]);
    let start = grid.pinned_run().unwrap().output_start.unwrap();
    grid.leave_alt_screen();
    assert_eq!(rows(&grid), ["abcd", "+efgh", "+ijkl", "x"]);
    assert_eq!((grid.resolve_row(start), grid.cursor), (Some(3), Pos { row: 2, col: 1 }));
}

/// Anchors from outside the grid follow their cells, count rows as if none had left history, and say
/// when their row was cut off.
#[test]
fn outside_anchors_follow_their_cells() {
    let mut grid = Grid::new(8, 2);
    grid.set_scrollback_limit(4);
    print(&mut grid, "abcdefghijkl\nmn\nop");
    grid.carriage_return();
    let mut anchors = [
        CellAnchor::cell(1, 1),
        CellAnchor::after(Some(1), 4),
        CellAnchor::cell(2, 7),
        CellAnchor::cell(99, 0),
    ];
    grid.resize_for(ResizeHost::Pty, 2, 2, &mut anchors);
    assert_eq!(rows(&grid), ["+ef", "+gh", "+ij", "+kl", "mn", "op"]);
    assert_eq!(grid.scrollback_evicted(), 2);
    let places = anchors.map(|anchor| (anchor.row, anchor.col));
    assert_eq!(places, [(Some(4), 1), (Some(5), 2), (Some(6), 1), (None, 0)]);
    // The row token of the oldest row counts the evicted ones.
    assert_eq!(grid.row_token(0).line, 2);
    let mut cut = [CellAnchor::cell(5, 0)];
    grid.goto(0, 0);
    grid.resize_for(ResizeHost::Pty, 2, 1, &mut cut);
    assert_eq!((cut[0].row, grid.row(0)[0].ch), (None, 'm'));
}

/// Only rows whose line does not fit both widths are copied, however long history is.
#[test]
fn a_window_drag_copies_only_the_rows_that_wrap() {
    let mut grid = Grid::new(80, 24);
    grid.set_scrollback_limit(4_000);
    for index in 0..3_000 {
        // Three lines take two rows each.
        let width = if index % 1_000 == 500 { 100 } else { 30 };
        print(&mut grid, &"x".repeat(width));
        print(&mut grid, "\n");
    }
    let copied = |grid: &mut Grid, cols, rows| {
        let before = COPIED_ROWS.get();
        grid.resize(cols, rows);
        COPIED_ROWS.get() - before
    };
    for cols in (60..80).rev() {
        assert_eq!(copied(&mut grid, cols, 24), 6, "{cols} columns");
    }
    assert_eq!(copied(&mut grid, 60, 30), 0, "a new height copies nothing");
    assert_eq!(copied(&mut grid, 120, 30), 6);
    assert_eq!(copied(&mut grid, 100, 30), 0, "every line fits both widths");
    assert_eq!(copied(&mut grid, 99, 30), 3);
}

/// One line of thousands of rows is copied a row at a time: it stays packed, and a screen so narrow
/// that history cannot hold it keeps the newest part.
#[test]
fn a_huge_line_stays_packed_and_bounded() {
    let mut grid = Grid::new(100, 4);
    grid.set_scrollback_limit(1_000);
    print(&mut grid, &"0123456789".repeat(8_000));
    assert_eq!(grid.scrollback_len(), 796);
    grid.resize(50, 4);
    assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (1_000, 596));
    assert!(grid.scrollback.slots().all(|slot| slot.read().packed()));
    assert_sound(&grid, "narrow");
    grid.resize(100, 4);
    assert_eq!((grid.scrollback_len(), rows(&grid)[5].len()), (498, 101));
}

/// While a shell edits a line it marked, the rows of its prompt are clipped, not wrapped: it counts
/// them by the old width when it draws them again. The output above wraps.
#[test]
fn a_live_prompt_is_left_to_its_shell() {
    let prompt = |redraw| {
        let mut grid = Grid::new(10, 5);
        print(&mut grid, "0123456789AB\n");
        grid.mark_semantic_prompt(
            PromptKind::Initial,
            Some(PromptOptions { redraw, ..PromptOptions::default() }),
        );
        print(&mut grid, "~/dir    |\n$ ");
        grid.mark_semantic_input(false);
        print(&mut grid, "command");
        grid
    };
    let cases = [
        (PromptRedraw::Full, vec!["01234567", "+89AB", "~/dir", "$ comman"]),
        (PromptRedraw::LastLine, vec!["01234567", "+89AB", "~/dir", "+ |", "$ comman"]),
        (PromptRedraw::Off, vec!["01234567", "+89AB", "~/dir", "+ |", "$ comman", "+d"]),
    ];
    for (redraw, expected) in cases {
        let mut grid = prompt(redraw);
        grid.resize(8, 5);
        assert_eq!(rows(&grid)[..expected.len()], expected, "{redraw:?}");
        // A console moves its own copy of every row, so nothing is left to the shell there.
        let mut grid = prompt(redraw);
        grid.resize_for(ResizeHost::Console, 8, 5, &mut []);
        assert_eq!(rows(&grid).last().unwrap(), "+d", "{redraw:?}");
        // A command that runs has no prompt to draw again.
        let mut grid = prompt(redraw);
        grid.mark_semantic_output();
        grid.resize(8, 5);
        assert_eq!(rows(&grid).last().unwrap(), "+d", "{redraw:?}");
    }
}

/// A screen that was full takes rows back from history when it gets higher, so making it lower and
/// higher again changes nothing. A cleared screen stays clear, and a console keeps its history.
#[test]
fn a_higher_screen_takes_rows_back_from_history() {
    let mut grid = Grid::new(8, 4);
    print(&mut grid, "0\n1\n2\n3\n4\n5");
    let before = (rows(&grid), grid.cursor, grid.lines_scrolled());
    grid.resize(8, 2);
    assert_eq!((grid.scrollback_len(), grid.cursor.row), (4, 1));
    grid.resize(8, 4);
    assert_eq!((rows(&grid), grid.cursor, grid.lines_scrolled()), before);
    grid.resize_for(ResizeHost::Console, 8, 6, &mut []);
    assert_eq!((grid.scrollback_len(), grid.cursor.row), (2, 3));
    grid.goto(0, 0);
    grid.erase_screen();
    grid.resize(8, 9);
    assert_eq!((grid.scrollback_len(), grid.cursor.row), (2, 0));
}

/// Rows that come back from history can be written again, whatever form history stored them in.
#[test]
fn rows_taken_back_from_history_can_be_written() {
    let mut grid = Grid::new(40, 3);
    let styled = |grid: &mut Grid, text: &str, foreground| {
        for character in text.chars() {
            grid.put_char(character, foreground, Color::Default, CellFlags::empty());
        }
        grid.carriage_return();
        grid.linefeed();
    };
    styled(&mut grid, "plain", Color::Default);
    styled(&mut grid, "color", Color::Indexed(3));
    styled(&mut grid, "direct", Color::Rgb(1, 2, 3));
    styled(&mut grid, "中文", Color::Default);
    styled(&mut grid, "", Color::Default);
    grid.resize(40, 1);
    assert_eq!(grid.scrollback_len(), 5);
    grid.resize(40, 6);
    assert_eq!(grid.scrollback_len(), 0);
    for row in 0..6 {
        grid.goto(row, 1);
        assert!(
            grid.try_put_ascii_run(b"XY", Color::Default, Color::Default, CellFlags::empty()) || {
                print(&mut grid, "XY");
                true
            }
        );
    }
    assert_eq!(rows(&grid), ["pXYin", "cXYor", "dXYect", " XY", " XY", " XY"]);
    assert_sound(&grid, "written");
}

/// A small deterministic generator, so a failing seed reproduces.
struct Seeded(u64);

impl Seeded {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

/// Random output and resizes on either host: a resize never changes a logical line or the place of
/// the cursor in its line, never splits a character, and never leaves history's totals wrong.
#[test]
fn a_resize_never_changes_the_text() {
    let styles = [
        (Color::Default, Color::Default),
        (Color::Indexed(2), Color::Default),
        (Color::Rgb(9, 8, 7), Color::Default),
    ];
    for seed in 0..60 {
        let mut random = Seeded(seed);
        let host = if seed % 2 == 0 { ResizeHost::Pty } else { ResizeHost::Console };
        let mut grid = Grid::new(12, 5);
        grid.set_scrollback_limit(100_000);
        for step in 0..120 {
            let context = format!("seed {seed} step {step}");
            match random.below(8) {
                0..=2 => {
                    let (foreground, background) = styles[random.below(3) as usize];
                    for _ in 0..random.below(30) {
                        let character = ['a', 'b', ' ', '中', '-'][random.below(5) as usize];
                        grid.put_char(character, foreground, background, CellFlags::empty());
                    }
                }
                3 => print(&mut grid, "\n"),
                4 => {
                    // An edit in the middle of the screen, at any row.
                    let row = random.below(u64::from(grid.rows)) as u16;
                    grid.goto(row, random.below(u64::from(grid.cols)) as u16);
                    print(&mut grid, "#");
                }
                5 => {
                    let _ = grid.freeze_display_view(None);
                }
                _ => {
                    let cols = 1 + random.below(24) as u16;
                    let lines_high = 1 + random.below(9) as u16;
                    // Rows below the cursor are cut when it is near the top, so go to the text's end.
                    if !grid.pending_wrap() || grid.used_rows() > grid.cursor.row + 1 {
                        let last = grid.used_rows() - 1;
                        grid.goto(last, grid.row(last).text_columns() as u16);
                    }
                    let before = lines(&grid);
                    let shown = rows(&grid);
                    let mut top = [CellAnchor::cell(grid.scrollback_len() as u64, 0)];
                    let anchored = grid.row(0)[0].clone();
                    grid.resize_for(host, cols, lines_high, &mut top);
                    assert!(
                        lines(&grid) == before,
                        "{context}: {cols}x{lines_high} changed {shown:?} into {:?}",
                        rows(&grid)
                    );
                    let place = grid.row_at_abs(top[0].row.unwrap()).unwrap();
                    assert_eq!(place[usize::from(top[0].col)].ch, anchored.ch, "{context}");
                    assert_sound(&grid, &context);
                }
            }
        }
    }
}

/// A cell cut off a prompt row, which is clipped for its shell, has no place on the new screen. The end of
/// the text stays at its column, past the last one, which tells that text was cut.
#[test]
fn a_cell_clipped_with_its_prompt_is_gone() {
    let mut grid = Grid::new(20, 3);
    grid.mark_semantic_prompt(PromptKind::Initial, Some(PromptOptions::default()));
    print(&mut grid, "$ ");
    grid.mark_semantic_input(false);
    print(&mut grid, "echo one");
    let mut anchors =
        [CellAnchor::cell(0, 3), CellAnchor::cell(0, 9), CellAnchor::after(Some(0), 10)];
    grid.resize_for(ResizeHost::Pty, 6, 3, &mut anchors);
    assert_eq!(anchors.map(|anchor| anchor.row), [Some(0), None, Some(0)]);
    assert_eq!((anchors[0].col, anchors[2].col), (3, 10));
}
