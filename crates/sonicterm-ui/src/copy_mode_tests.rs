use super::*;
use sonicterm_grid::grid::Color;

// --- fixtures -------------------------------------------------------------

/// Write `text` onto the current cursor row of `grid`, one `put_char` per
/// codepoint so wide chars and combining marks land in real cells/extras.
fn write(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
}

/// A single-visible-row grid holding `text`, wide enough to avoid autowrap.
fn grid_with_line(text: &str, cols: u16) -> Grid {
    let mut grid = Grid::new(cols, 1);
    write(&mut grid, text);
    grid
}

fn blank_grid(cols: u16, rows: u16) -> Grid {
    Grid::new(cols, rows)
}

// --- QuickSelectState::from_viewport + text_for_hint --------------------------

#[test]
fn from_grid_finds_ascii_url_with_grid_columns() {
    // "see http://a.co" — url starts at col 4, last url char 'o' at col 14.
    let grid = grid_with_line("see http://a.co", 20);
    let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(quick_select.hints.len(), 1);
    let entry = &quick_select.hints[0];
    assert_eq!(entry.hint, "a");
    assert_eq!(entry.row, 0);
    assert_eq!(entry.col_start, 4);
    assert_eq!(entry.col_end, 14);
    assert_eq!(entry.text, "http://a.co");
}

#[test]
fn hints_are_listed_in_order_and_lettered_from_the_cursors_row() {
    let mut grid = Grid::new(40, 2);
    write(&mut grid, "http://a.com x https://b.org");
    grid.goto(1, 0);
    write(&mut grid, "mailto:c@d.io");
    let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    let seen: Vec<(&str, usize, &str)> = quick_select
        .hints
        .iter()
        .map(|entry| (entry.hint.as_str(), entry.row, entry.text.as_str()))
        .collect();
    assert_eq!(
        seen,
        vec![("b", 0, "http://a.com"), ("c", 0, "https://b.org"), ("a", 1, "mailto:c@d.io"),]
    );
}

#[test]
fn from_grid_recognizes_all_supported_schemes() {
    for url in ["http://a.co", "https://a.co", "mailto:a@b.co", "file://x/y"] {
        let grid = grid_with_line(url, 40);
        let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
        assert_eq!(quick_select.hints.len(), 1, "expected a hint for {url}");
        assert_eq!(quick_select.hints[0].text, url);
    }
}

#[test]
fn from_grid_ignores_unsupported_schemes() {
    for text in ["ftp://a.co", "ws://a.co", "just words", "a.co no scheme"] {
        let grid = grid_with_line(text, 40);
        let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
        assert!(quick_select.hints.is_empty(), "did not expect a hint for {text:?}");
    }
}

#[test]
fn from_grid_scans_absolute_rows_with_scrollback_offset() {
    let mut grid = Grid::new(20, 2);
    // Push two rows into scrollback so the visible window is offset.
    write(&mut grid, "top");
    grid.linefeed();
    write(&mut grid, "second");
    grid.scroll_up(2);
    assert_eq!(grid.scrollback_len(), 2);
    // Now write a URL into the (blank) first visible row.
    grid.goto(0, 0);
    write(&mut grid, "http://x.io");
    let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(quick_select.hints.len(), 1);
    // Row is scrollback-absolute: first visible row == scrollback_len().
    assert_eq!(quick_select.hints[0].row, grid.scrollback_len());
}

/// Past 26 matches the farthest rows get two letters and the nearest keep one, and typing the
/// first of two letters leaves only the hints it starts.
#[test]
fn many_matches_take_two_letters_nearest_first() {
    let mut grid = Grid::new(16, 30);
    for row in 0..30u16 {
        grid.goto(row, 0);
        write(&mut grid, &format!("http://a.co/{row:02}"));
    }
    let mut quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(quick_select.hints.len(), 30);
    assert_eq!(quick_select.text_for_hint("a"), Some("http://a.co/29"), "the cursor's row");
    assert_eq!(quick_select.text_for_hint("y"), Some("http://a.co/05"));
    assert_eq!(quick_select.text_for_hint("za"), Some("http://a.co/04"));
    assert_eq!(quick_select.text_for_hint("ze"), Some("http://a.co/00"));
    assert_eq!(quick_select.type_letter('Z'), None);
    let left: Vec<&str> = quick_select.remaining().map(|(_, letters)| letters).collect();
    assert_eq!(left, ["e", "d", "c", "b", "a"], "only the last letter is left to type");
    assert_eq!(quick_select.type_letter('q'), None, "no hint is `zq`");
    assert_eq!(quick_select.typed, "z");
    assert_eq!(quick_select.type_letter('b'), Some("http://a.co/03"));
    quick_select.untype();
    assert_eq!(quick_select.remaining().count(), 30);
    assert_eq!(quick_select.type_letter('b'), Some("http://a.co/28"));
}

/// With more matches than two letters can name, the nearest ones are labelled and the scan still
/// reads each displayed row once.
#[test]
fn the_farthest_matches_past_the_last_label_get_none() {
    let mut grid = Grid::new(80, 100);
    for row in 0..100u16 {
        grid.goto(row, 0);
        write(&mut grid, "a/b c/d e/f g/h i/j k/l m/n o/p");
    }
    let (quick_select, rows_visited) = QuickSelectState::scan_viewport(&grid, 0, PathStyle::Posix);
    assert_eq!((quick_select.hints.len(), rows_visited), (676, 100));
    assert_eq!(quick_select.hints[0].row, 15, "84 rows of 8, and 4 of the next");
}

/// Paths and hashes are labelled beside URLs, at their grid columns past wide text, and a wrapped
/// one is copied whole.
#[test]
fn paths_and_hashes_get_hints_too() {
    let mut grid = Grid::new(20, 4);
    write(&mut grid, "\u{4f60}\u{597d} src/a.rs:7");
    grid.goto(1, 0);
    write(&mut grid, "d52bbcbe perf: \u{4f60} /a/long/path.txt x");
    let (quick_select, _) = QuickSelectState::scan_viewport(&grid, 0, PathStyle::Posix);
    let seen: Vec<_> = quick_select
        .hints
        .iter()
        .map(|hint| (hint.row, hint.col_start, hint.text.as_str()))
        .collect();
    assert_eq!(seen, [(0, 5, "src/a.rs"), (1, 0, "d52bbcbe"), (1, 18, "/a/long/path.txt")]);
}

/// A path or hash the view cuts at either edge may be only a part, so it gets no hint; the next
/// whole one on the same line does.
#[test]
fn a_path_cut_by_either_edge_of_the_view_gets_no_hint() {
    let mut grid = Grid::new(16, 3);
    write(&mut grid, "x /very/long/directory/a.txt b/c /another/long/one");
    let hints_at = |view_top: usize| -> Vec<String> {
        let (quick_select, _) = QuickSelectState::scan_viewport(&grid, view_top, PathStyle::Posix);
        quick_select.hints.into_iter().map(|hint| hint.text).collect()
    };
    assert_eq!(grid.scrollback_len(), 1);
    assert_eq!(hints_at(0), ["/very/long/directory/a.txt", "b/c"], "the last one goes on below");
    assert_eq!(hints_at(1), ["b/c", "/another/long/one"], "the first one began above");
}

#[test]
fn from_grid_maps_columns_across_leading_wide_cell() {
    // '中' is a wide cell: occupies grid columns 0 and 1 (WIDE + WIDE_CONT)
    // but only one `char`. The URL 'h' therefore sits at grid column 2.
    // A char-count mapping would report col_start = 1 — the regression.
    let grid = grid_with_line("中http://a.co", 20);
    let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(quick_select.hints.len(), 1);
    let entry = &quick_select.hints[0];
    assert_eq!(entry.text, "http://a.co");
    assert_eq!(entry.col_start, 2, "wide lead cell must not shift the URL left");
    // 11 url chars starting at col 2 → last char at col 12.
    assert_eq!(entry.col_end, 12);
}

#[test]
fn from_grid_maps_columns_across_leading_combining_mark() {
    // 'e' + combining acute (U+0301) is ONE grid cell (mark stored in
    // extras) but TWO chars / three bytes. The URL 'h' sits at grid
    // column 1. A byte/char mapping would over-count and report col 2.
    let grid = grid_with_line("e\u{0301}http://a.co", 20);
    let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(quick_select.hints.len(), 1);
    let entry = &quick_select.hints[0];
    assert_eq!(entry.text, "http://a.co");
    assert_eq!(entry.col_start, 1, "combining mark must not shift the URL right");
    assert_eq!(entry.col_end, 11);
}

#[test]
fn text_for_hint_is_case_insensitive_and_misses_are_none() {
    let grid = grid_with_line("http://a.co", 20);
    let quick_select = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(quick_select.text_for_hint("a"), Some("http://a.co"));
    assert_eq!(quick_select.text_for_hint("A"), Some("http://a.co"));
    assert_eq!(quick_select.text_for_hint("b"), None);
}

// --- cursor movement / clamping ------------------------------------------

#[test]
fn move_left_saturates_at_zero() {
    let grid = blank_grid(10, 3);
    let mut state = CopyModeState::new_at((0, 1));
    state.move_left(&grid);
    assert_eq!(state.cursor, (0, 1));
}

#[test]
fn move_right_clamps_to_last_column() {
    let grid = blank_grid(5, 3); // max col = 4
    let mut state = CopyModeState::new_at((4, 0));
    state.move_right(&grid);
    assert_eq!(state.cursor, (4, 0));
}

#[test]
fn move_up_saturates_and_down_clamps_to_last_row() {
    let grid = blank_grid(5, 3); // max row = 2 (no scrollback)
    let mut top = CopyModeState::new_at((1, 0));
    top.move_up(&grid);
    assert_eq!(top.cursor, (1, 0));

    let mut bottom = CopyModeState::new_at((1, 2));
    bottom.move_down(&grid);
    assert_eq!(bottom.cursor, (1, 2));
}

#[test]
fn move_line_end_lands_on_last_non_blank_then_home_resets() {
    let grid = grid_with_line("hi", 10); // 'h' col0, 'i' col1, rest blank
    let mut state = CopyModeState::new_at((5, 0));
    state.move_line_end(&grid);
    assert_eq!(state.cursor.0, 1);
    state.move_line_start(&grid);
    assert_eq!(state.cursor.0, 0);
}

#[test]
fn move_line_end_on_blank_row_uses_last_column() {
    let grid = blank_grid(8, 1); // max col 7, fully blank
    let mut state = CopyModeState::new_at((0, 0));
    state.move_line_end(&grid);
    assert_eq!(state.cursor.0, 7);
}

#[test]
fn move_top_and_bottom_clamp_column_and_row() {
    let grid = blank_grid(6, 4); // max col 5, max row 3
    let mut state = CopyModeState::new_at((5, 2));
    state.move_top(&grid);
    assert_eq!(state.cursor, (5, 0));
    state.move_bottom(&grid);
    assert_eq!(state.cursor, (5, 3));
}

#[test]
fn stale_cursor_beyond_grid_is_clamped_on_next_move() {
    let grid = blank_grid(4, 2); // max col 3, max row 1
    let mut state = CopyModeState::new_at((99, 99));
    state.move_left(&grid); // clamps to (3,1) then steps left
    assert_eq!(state.cursor, (2, 1));
}

#[test]
fn move_word_fwd_crosses_row_boundary() {
    let mut grid = Grid::new(6, 2);
    write(&mut grid, "ab"); // row 0: a b _ _ _ _
    grid.goto(1, 0);
    write(&mut grid, "cd"); // row 1: c d
    let mut state = CopyModeState::new_at((0, 0)); // on 'a'
    state.move_word_fwd(&grid);
    assert_eq!(state.cursor, (0, 1)); // next word starts at 'c' on row 1
}

#[test]
fn move_word_back_crosses_row_boundary() {
    let mut grid = Grid::new(6, 2);
    write(&mut grid, "ab");
    grid.goto(1, 0);
    write(&mut grid, "cd");
    let mut state = CopyModeState::new_at((0, 1)); // on 'c'
    state.move_word_back(&grid);
    assert_eq!(state.cursor, (0, 0)); // back to start of 'ab' on row 0
}

// --- anchor / selection transitions --------------------------------------

#[test]
fn start_select_sets_anchor_once_and_enters_select_mode() {
    let grid = blank_grid(10, 3);
    let mut state = CopyModeState::new_at((2, 1));
    state.start_select();
    assert_eq!(state.mode, CopyMode::Select);
    assert_eq!(state.anchor, Some((2, 1)));
    // Moving then re-calling must not move the anchor.
    state.move_right(&grid);
    state.start_select();
    assert_eq!(state.anchor, Some((2, 1)));
}

#[test]
fn selected_range_normalizes_reversed_selection() {
    let mut state = CopyModeState::new_at((3, 4));
    state.start_select();
    // Move cursor "above/left" of the anchor so cursor < anchor.
    state.cursor = (1, 2);
    let (start, end) = state.selected_range().expect("anchored selection");
    assert_eq!(start, (1, 2));
    assert_eq!(end, (3, 4));
}

#[test]
fn selected_range_is_none_without_anchor() {
    let mut state = CopyModeState::new_at((0, 0));
    assert_eq!(state.selected_range(), None);
    state.mode = CopyMode::Select; // mode alone, still no anchor
    assert_eq!(state.selected_range(), None);
}

// --- read-only guards -----------------------------------------------------

#[test]
fn read_only_blocks_start_select() {
    let mut state = CopyModeState::read_only_at((1, 1));
    assert!(state.is_read_only());
    state.start_select();
    assert_eq!(state.anchor, None);
    assert_eq!(state.mode, CopyMode::Cursor);
    assert_eq!(state.selected_range(), None);
}

#[test]
fn read_only_suppresses_range_even_with_anchor() {
    // Build a selection first, then flip read_only on to prove the guard
    // is enforced at read time, not only at start_select time.
    let mut state = CopyModeState::new_at((2, 0));
    state.start_select();
    state.cursor = (5, 0);
    assert!(state.selected_range().is_some());
    state.read_only = true;
    assert_eq!(state.selected_range(), None);
}

// --- quick-select lifecycle ----------------------------------------------

#[test]
fn quick_select_lifecycle_set_query_clear() {
    let grid = grid_with_line("http://a.co", 20);
    let mut state = CopyModeState::new_at((0, 0));
    assert!(state.quick_select.is_none());

    state.quick_select = Some(QuickSelectState::from_viewport(&grid, grid.scrollback_len()));
    let quick_select = state.quick_select.as_ref().unwrap();
    assert_eq!(quick_select.hints.len(), 1);
    assert_eq!(quick_select.text_for_hint("a"), Some("http://a.co"));

    state.quick_select = None;
    assert!(state.quick_select.is_none());
}

// --- production shapes: read-only entry and quick-select snapshot ----------

/// A read-only state must not expose a selection, however it was driven.
fn assert_no_selection(state: &CopyModeState, label: &str) {
    assert_eq!(state.anchor, None, "anchor set {label}");
    assert_eq!(state.mode, CopyMode::Cursor, "mode left Cursor {label}");
    assert_eq!(state.selected_range(), None, "range produced {label}");
}

#[test]
fn read_only_entry_yields_no_selection_through_full_key_sequence() {
    let mut grid = Grid::new(20, 2);
    write(&mut grid, "alpha beta");
    grid.goto(1, 0);
    write(&mut grid, "gamma delta");

    // The shape entering copy mode builds: read-only, unanchored, no hints.
    let mut state = CopyModeState::read_only_at((0, 0));
    assert!(state.is_read_only());
    assert!(state.quick_select.is_none());

    // Every motion the key handler can reach, with `start_select` interleaved
    // the way pressing `v` between motions would drive it.
    state.start_select();
    assert_no_selection(&state, "after start_select at origin");

    state.move_right(&grid);
    state.move_down(&grid);
    assert_eq!(state.cursor, (1, 1), "read-only suppresses selection, not motion");
    state.start_select();
    assert_no_selection(&state, "after start_select mid-grid");

    state.move_word_fwd(&grid);
    state.move_line_end(&grid);
    state.move_bottom(&grid);
    state.start_select();
    assert_no_selection(&state, "after start_select at bottom");

    state.move_word_back(&grid);
    state.move_line_start(&grid);
    state.move_top(&grid);
    state.move_left(&grid);
    state.move_up(&grid);
    state.start_select();
    assert_no_selection(&state, "after full traversal");
}

#[test]
fn quick_select_shape_has_no_anchor_or_range() {
    let grid = grid_with_line("http://a.co", 20);
    // The shape entering quick select builds: not read-only, hints attached.
    let mut state = CopyModeState::new_at((0, grid.scrollback_len()));
    state.quick_select = Some(QuickSelectState::from_viewport(&grid, grid.scrollback_len()));

    assert!(!state.is_read_only());
    assert_eq!(state.quick_select.as_ref().unwrap().hints.len(), 1);
    // Not read-only, yet still no range: the hint path never anchors.
    assert_eq!(state.anchor, None);
    assert_eq!(state.mode, CopyMode::Cursor);
    assert_eq!(state.selected_range(), None);

    // A hint keypress copies hint text, and copying leaves the range absent.
    assert_eq!(state.quick_select.as_ref().unwrap().text_for_hint("a"), Some("http://a.co"));
    assert_eq!(state.selected_range(), None);
}

#[test]
fn quick_select_text_is_a_snapshot_immune_to_later_grid_writes() {
    let mut grid = grid_with_line("http://a.co", 20);
    let captured = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(captured.text_for_hint("a"), Some("http://a.co"));

    // The pane keeps producing output: overwrite the scanned row in place.
    grid.goto(0, 0);
    write(&mut grid, "http://b.co");

    // A fresh scan sees the new text, so the grid really did change...
    assert_eq!(
        QuickSelectState::from_viewport(&grid, grid.scrollback_len()).text_for_hint("a"),
        Some("http://b.co")
    );
    // ...while the captured snapshot still yields what it scanned.
    assert_eq!(captured.text_for_hint("a"), Some("http://a.co"));
    assert_eq!(captured.hints[0].text, "http://a.co");
}

#[test]
fn quick_select_text_survives_scrollback_shift() {
    let mut grid = Grid::new(20, 2);
    write(&mut grid, "http://a.co");
    let captured = QuickSelectState::from_viewport(&grid, grid.scrollback_len());
    assert_eq!(captured.hints[0].row, 0);

    // Output scrolls the scanned row out of the visible window.
    grid.scroll_up(1);
    assert_eq!(grid.scrollback_len(), 1);

    // The hint's row is stale now, but the text it copies is intact.
    assert!(QuickSelectState::from_viewport(&grid, grid.scrollback_len()).hints.is_empty());
    assert_eq!(captured.text_for_hint("a"), Some("http://a.co"));
}

/// On a scrolled-back view quick select labels only the URLs on the displayed rows, history ones
/// included, at their scrollback-absolute rows and grid columns; the live screen's URL, which is
/// not displayed, gets no hint. On the live view the same grid labels only the live screen's.
#[test]
fn from_viewport_labels_only_the_displayed_rows() {
    let mut grid = Grid::new(30, 2);
    for line in ["old http://h.co", "plain", "mid https://m.io", "live http://l.co"] {
        write(&mut grid, line);
        grid.carriage_return();
        grid.linefeed();
    }
    // Rows 0..3 are history (the last linefeed scrolled one more); the screen shows the rest.
    let history_rows = grid.scrollback_len();
    assert!(history_rows >= 3, "the fixture scrolls rows into history");
    let scrolled = QuickSelectState::from_viewport(&grid, 1);
    let seen: Vec<(usize, usize, &str)> =
        scrolled.hints.iter().map(|hint| (hint.row, hint.col_start, hint.text.as_str())).collect();
    assert_eq!(seen, vec![(2, 4, "https://m.io")], "row 1 is plain, row 2 holds the history URL");
    let top = QuickSelectState::from_viewport(&grid, 0);
    assert_eq!(top.hints[0].text, "http://h.co");
    assert_eq!((top.hints[0].row, top.hints[0].col_start), (0, 4));
    let live = QuickSelectState::from_viewport(&grid, history_rows);
    assert!(live.hints.iter().all(|hint| hint.row >= history_rows), "{:?}", live.hints);
    assert!(!live.hints.iter().any(|hint| hint.text == "https://m.io"));
}

/// Hint rows are scrollback-relative, so a history eviction after the scan moves every hint's
/// content up one row: `hint_row_now` follows it to the row that still holds the hint's text, and
/// a hint whose own row was evicted has no row left to draw on.
#[test]
fn hint_rows_follow_history_eviction_after_the_scan() {
    let mut grid = Grid::new(30, 2);
    grid.set_scrollback_limit(3);
    // "one" is evicted while writing, so history holds the two URL rows and "four"; the view at
    // row 0 shows both URL rows.
    for line in ["one", "two http://a.co", "three http://b.co", "four", "five"] {
        write(&mut grid, line);
        grid.carriage_return();
        grid.linefeed();
    }
    let quick_select = QuickSelectState::from_viewport(&grid, 0);
    assert_eq!(quick_select.scrollback_evicted, grid.scrollback_evicted());
    let row_text = |grid: &Grid, row: usize| -> String {
        grid.row_at_abs(row as u64).unwrap().iter().map(|cell| cell.ch).collect()
    };
    let hint = quick_select.hints.first().expect("a hint on the top history row");
    assert!(row_text(&grid, hint.row).contains(&hint.text));
    write(&mut grid, "six");
    grid.carriage_return();
    grid.linefeed();
    let evicted = grid.scrollback_evicted();
    assert_eq!(evicted, quick_select.scrollback_evicted + 1, "one more row evicted");
    for hint in &quick_select.hints {
        // When: the hint's own row was evicted, it has no row; otherwise its text is still there.
        match quick_select.hint_row_now(hint, evicted) {
            Some(row) => assert!(row_text(&grid, row).contains(&hint.text), "{hint:?}"),
            None => assert_eq!(hint.row, 0, "only a top-row hint can be evicted"),
        }
    }
    let survivor = quick_select.hints.iter().find(|hint| hint.row > 0).expect("a hint survives");
    // The scan-time row now holds other text: drawing at it would label the wrong row.
    assert!(!row_text(&grid, survivor.row).contains(&survivor.text));
    assert_eq!(quick_select.hint_row_now(&quick_select.hints[0], evicted), None);
}

/// A URL the terminal wrapped onto the next rows is one URL: one hint at its first cell copies all
/// of it, while the same rows broken by a hard line feed stay separate.
#[test]
fn a_wrapped_url_gets_one_hint_with_its_whole_text() {
    let url = "https://example.com/a/long/path?query=1";
    for prefix in ["", "see ", "\u{4f60}e\u{301} "] {
        let mut grid = Grid::new(16, 6);
        write(&mut grid, prefix);
        write(&mut grid, url);
        write(&mut grid, ". http://b.co");
        let quick_select = QuickSelectState::from_viewport(&grid, 0);
        let texts: Vec<_> = quick_select.hints.iter().map(|hint| hint.text.as_str()).collect();
        assert_eq!(texts, [url, "http://b.co"], "{prefix:?}");
        let first = &quick_select.hints[0];
        let prefix_columns = match prefix {
            "" => 0,
            // `see ` is four columns; the other prefix is a wide glyph, a marked letter and a space.
            _ => 4,
        };
        assert_eq!((first.row, first.col_start, first.col_end), (0, prefix_columns, 15));
    }

    let mut grid = Grid::new(16, 6);
    write(&mut grid, &url[..16]);
    grid.carriage_return();
    grid.linefeed();
    // Windows allows no question mark in a path.
    write(&mut grid, url[16..].trim_end_matches("?query=1"));
    let hard_broken = QuickSelectState::from_viewport(&grid, 0);
    // The second row is a relative path of its own.
    assert_eq!(hard_broken.hints.len(), 2);
    // The first row ends in a full stop, which a URL of its own never keeps.
    assert_eq!(hard_broken.hints[0].text, "https://example");
}

/// Only displayed rows are read. A URL that continues below the last one is cut there, so it gets
/// no hint rather than a wrong one; the rest of a URL that began above has no scheme and gets none.
#[test]
fn a_url_cut_by_the_viewport_edge_gets_no_hint() {
    let mut grid = Grid::new(16, 2);
    for line in ["http://t.co", "https://example.com/a/long/path."] {
        write(&mut grid, line);
        grid.carriage_return();
        grid.linefeed();
    }
    write(&mut grid, "https://live.example/one/two/three");
    // Rows: the short URL, the long one on two rows, and the live one on three.
    let hints_at = |view_top: usize| -> Vec<(usize, String)> {
        QuickSelectState::from_viewport(&grid, view_top)
            .hints
            .iter()
            .map(|hint| (hint.row, hint.text.clone()))
            .collect()
    };
    assert_eq!(hints_at(0), [(0, "http://t.co".to_owned())]);
    assert_eq!(hints_at(1), [(1, "https://example.com/a/long/path".to_owned())]);
    assert_eq!(hints_at(2), [], "row 2 continues row 1, and row 3 is cut at the bottom");
    assert_eq!(hints_at(3), [], "the live URL's third row is below the view");
    // A URL that ends before the cut is whole, even on a row that continues below.
    let mut grid = Grid::new(16, 1);
    write(&mut grid, "http://a.co and more text");
    assert_eq!(QuickSelectState::from_viewport(&grid, 0).hints[0].text, "http://a.co");
    // The visible part can be exactly as long as the scanner accepts, so one more character is
    // refused rather than joined; that is still a cut URL. The same text on its own is whole.
    let longest = format!("https://example.com/{}", "a".repeat(4096 - 20));
    for (hidden_rest, hint_count) in [("", 1), ("bc", 0)] {
        let mut grid = Grid::new(128, 32);
        write(&mut grid, &longest);
        write(&mut grid, hidden_rest);
        assert_eq!(QuickSelectState::from_viewport(&grid, 0).hints.len(), hint_count);
    }
}

/// `b` reaches the first character of a word whatever its characters' widths, across rows, and
/// moves the same way while selecting.
#[test]
fn backward_word_motion_steps_over_wide_characters_whole() {
    let mixed = "\u{4e2d}\u{6587} a\u{4e2d}b_c \u{4e2d}";
    for (text, stops) in
        [("\u{4e2d}\u{6587} foo", vec![5, 0]), (mixed, vec![12, 5, 0]), ("ab  cd_e", vec![4, 0])]
    {
        let grid = grid_with_line(text, 16);
        let mut reading = CopyModeState::read_only_at((15, 0));
        let mut selecting = CopyModeState::new_at((15, 0));
        selecting.start_select();
        for stop in stops {
            reading.move_word_back(&grid);
            assert_eq!(reading.cursor, (stop, 0), "{text}");
            selecting.move_word_back(&grid);
            // The far end stays where the selection began while the cursor extends it.
            assert_eq!(selecting.selected_range(), Some(((stop, 0), (15, 0))), "{text}");
        }
    }
    let mut grid = Grid::new(6, 2);
    write(&mut grid, "x \u{4e2d}\u{6587}");
    grid.goto(1, 0);
    write(&mut grid, " y");
    let mut state = CopyModeState::read_only_at((1, 1));
    state.move_word_back(&grid);
    assert_eq!(state.cursor, (2, 0), "the previous row's word starts at its first wide character");
}

/// A wrapped line copies as one line after its pane grew or shrank in height.
#[test]
fn a_height_change_keeps_a_wrapped_line_whole_when_copied() {
    let mut grid = Grid::new(4, 3);
    write(&mut grid, "abcdef");
    for rows in [3, 6, 2] {
        grid.resize(4, rows);
        let copied = crate::selection::plain_text_from_grid_range(&grid, (0, 0), (3, 1));
        assert_eq!(copied, "abcdef", "at {rows} rows");
    }
}

/// The blank column before a wide character that wrapped does not split a path.
#[test]
fn a_padding_column_does_not_split_a_quick_select_match() {
    for (cols, text) in [(5, "abc/文件.txt"), (7, "/a/bc/文件.txt")] {
        let mut grid = blank_grid(cols, 6);
        write(&mut grid, text);
        assert!(grid.row(1).wrap_padded());
        let state = QuickSelectState::scan_viewport(&grid, 0, PathStyle::Posix).0;
        let found: Vec<_> = state.hints.iter().map(|hint| hint.text.as_str()).collect();
        assert_eq!(found, [text]);
        // The match reaches the last column that has text.
        assert_eq!((state.hints[0].col_start, state.hints[0].col_end), (0, usize::from(cols) - 2));
    }
}

/// A match is shown only while each of its characters is in place, through the rows that continue it. The
/// blank before a wide character that wrapped is no part of it.
#[test]
fn a_match_is_shown_only_as_a_whole() {
    let hint = |text: &str| QuickSelectHint {
        hint: String::new(),
        row: 0,
        col_start: 2,
        col_end: 0,
        text: text.into(),
    };
    let mut grid = grid_with_line("> /tmp/a中e\u{301}", 12);
    assert_eq!(hint("/tmp/a中e\u{301}").shown_through(&grid, 0, 2), Some(10));
    assert_eq!(hint("/tmp/a").shown_through(&grid, 0, 2), Some(7), "a part of the row");
    assert_eq!(hint("/tmp/b").shown_through(&grid, 0, 2), None);
    assert_eq!(hint("/tmp/a中e").shown_through(&grid, 0, 2), None, "the accent is missing");
    assert_eq!(hint("/tmp/a").shown_through(&grid, 0, 40), None, "past the row");
    assert_eq!(hint("/tmp/a").shown_through(&grid, 9, 2), None, "below the screen");
    grid.resize(9, grid.rows);
    let row = grid.scrollback_len();
    let first = (0..=row).find(|row| visible_row(&grid, *row).unwrap()[0].ch == '>').unwrap();
    assert_eq!(hint("/tmp/a中e\u{301}").shown_through(&grid, first, 2), Some(7));
    assert_eq!(hint("/tmp/a中e\u{301}!").shown_through(&grid, first, 2), None);
}
