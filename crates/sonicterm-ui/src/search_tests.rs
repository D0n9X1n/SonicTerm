use super::*;
use sonicterm_grid::grid::{Cell, Color};

fn state_with_matches() -> SearchState {
    let mut search = SearchState::new();
    search.matches = vec![
        MatchRange { row: 10, col_start: 2, col_end: 5 },
        MatchRange { row: 20, col_start: 8, col_end: 9 },
        MatchRange { row: 30, col_start: 1, col_end: 3 },
    ];
    search
}

/// Publishing or navigating a result shares its immutable ranges. A later write must detach first.
#[test]
fn search_snapshots_share_matches_until_a_write() {
    let mut search = state_with_matches();
    let published = search.clone();
    search.next();
    assert_eq!(search.matches.as_ptr(), published.matches.as_ptr());
    search.matches[0].row += 1;
    assert_eq!(published.matches[0].row, 10);
    assert_ne!(search.matches.as_ptr(), published.matches.as_ptr());
}

/// Worker refreshes replace only scan state; navigation, text selection and subsequent edits belong to the field.
#[test]
fn prepared_search_retains_navigation_and_rejects_a_retyped_query() {
    let mut grid = grid_with_lines(12, 3, &["abc", "abc", "abc"]);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.set_query("abc", &grid);
    let mut worker = field.clone();
    field.next();
    field.next();
    field.select_all();
    grid.goto(2, 0);
    write_text(&mut grid, "xyz");
    assert!(worker.maybe_refresh_for_revision(&grid));
    assert!(field.adopt_prepared(&worker, 0));
    assert_eq!(field.current, Some(1));
    assert_eq!(field.selected_text(), Some("abc"));
    assert_eq!(field.matches.as_ptr(), worker.matches.as_ptr());
    assert_eq!(field.work(), worker.work());
    assert!(!field.maybe_refresh_for_revision(&grid));
    let epoch = field.query_epoch();
    field.set_query("xyz", &grid);
    field.set_query("abc", &grid);
    assert_ne!(field.query_epoch(), epoch);
    assert!(!field.adopt_prepared(&worker, 0));
}

/// A pane switch transfers the query, not the old pane's revision, eviction baseline or focus.
#[test]
fn prepared_search_accepts_rebound_pane_and_lower_revision_replacement() {
    let mut old = grid_with_lines(10, 2, &["abc", "abc", "abc", "abc"]);
    old.set_scrollback_limit(0);
    let next = grid_with_lines(10, 2, &["abc", "abc"]);
    assert_eq!(old.screen_epoch(), next.screen_epoch());
    assert!(old.revision() > next.revision());
    assert!(old.scrollback_evicted() > next.scrollback_evicted());
    for pane in [7, 8] {
        let mut field = SearchState::new();
        field.bind_pane(7);
        field.set_query("abc", &old);
        field.anchor_to_viewport(1);
        let previous = field.clone();
        field.bind_pane(pane);
        let mut worker = field.clone();
        worker.invalidate_for_new_grid();
        assert!(worker.maybe_refresh_for_revision(&next));
        assert!(field.adopt_prepared(&worker, 0), "pane {pane}");
        assert_eq!(field.current, Some(0));
        assert!(!field.maybe_refresh_for_revision(&next));
        if pane != 7 {
            assert!(!field.adopt_prepared(&previous, 0));
        }
    }
}

/// A rebound field must accept a fresh scan even if the pane switch was already marked for rescan.
#[test]
fn prepared_search_consumes_the_pending_rebind_and_keeps_the_matcher() {
    let mut grid = grid_with_lines(10, 2, &["abc", "abc"]);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.set_query("abc", &grid);
    let builds = field.work().matcher_builds;
    let mut worker = field.clone();
    worker.bind_pane(8);
    field.bind_pane(8);
    assert!(worker.maybe_refresh_for_revision(&grid));
    assert!(field.adopt_prepared(&worker, 0));
    assert!(!field.maybe_refresh_for_revision(&grid));
    assert_eq!(field.work().matcher_builds, builds);
    grid.goto(0, 0);
    write_text(&mut grid, "xyz");
    assert!(worker.maybe_refresh_for_revision(&grid));
    assert!(field.adopt_prepared(&worker, 0));
    assert_eq!(field.work().matcher_builds, builds);
    grid.resize(12, 3);
    assert!(worker.maybe_refresh_for_revision(&grid));
    assert!(field.adopt_prepared(&worker, 0));
    assert_eq!(field.work().matcher_builds, builds);
}

/// An edit seed can initialize a fresh worker only on the grid that produced its matches.
#[test]
fn prepared_search_seed_distinguishes_equal_revision_grids() {
    let original = grid_with_lines(10, 2, &["abc"]);
    let other = grid_with_lines(10, 2, &["xyz"]);
    let mut search = SearchState::new();
    search.set_query("abc", &original);
    assert_eq!(original.revision(), other.revision());
    assert!(search.scanned_grid(&original));
    assert!(!search.scanned_grid(&other));
}

#[test]
fn first_enter_selects_nearest_match_to_cursor() {
    let mut search = state_with_matches();
    search.select_nearest(19, 0);
    assert_eq!(search.current, Some(1));
    assert_eq!(search.requested_scroll_row, Some(20));
}

#[test]
fn arrow_direction_selects_relative_to_cursor_when_unselected() {
    let mut down = state_with_matches();
    down.next_from(20, 8);
    assert_eq!(down.current, Some(2));

    let mut up = state_with_matches();
    up.prev_from(20, 8);
    assert_eq!(up.current, Some(0));
}

/// Viewport anchoring retains global indices and never queues a scroll while typing.
#[test]
fn viewport_anchor_uses_document_order_without_scrolling() {
    let mut search = state_with_matches();
    for (top, expected) in [(0, 0), (10, 0), (11, 1), (30, 2), (31, 2)] {
        search.anchor_to_viewport(top);
        assert_eq!(search.current, Some(expected));
        assert_eq!(search.requested_scroll_row, None);
    }
    search.matches.clear();
    search.anchor_to_viewport(0);
    assert_eq!(search.current, None);
}

/// Rebinding two equal-revision grids must discard the prior pane's match identity.
#[test]
fn pane_identity_invalidates_equal_revision_matches() {
    let grid = Grid::new(20, 2);
    let mut search = state_with_matches();
    search.bind_pane(7);
    search.refresh(&grid);
    search.results = state_with_matches().results;
    search.current = Some(1);
    search.bind_pane(8);
    assert_eq!(search.current, None);
    assert!(search.maybe_refresh_for_revision(&grid));
    assert!(search.matches.is_empty());
}

#[test]
fn search_ignores_newline_input() {
    let grid = Grid::new(10, 2);
    let mut search = SearchState::new();
    search.input_char('a', &grid);
    search.input_char('\n', &grid);
    search.input_char('\r', &grid);
    search.input_char('b', &grid);
    assert_eq!(search.query, "ab");
}

#[test]
fn search_accepts_ime_commit_text_as_single_line() {
    let grid = Grid::new(10, 2);
    let mut search = SearchState::new();
    search.input_str("你\r\n好\n世界", &grid);
    assert_eq!(search.query, "你好世界");
}

#[test]
fn search_inserts_committed_text_at_the_unicode_caret() {
    let grid = Grid::new(20, 2);
    let mut search = SearchState::new();
    search.set_query("你🙂好", &grid);
    search.apply_text_edit(crate::text_edit::TextEdit::MoveStart, &grid);
    search.apply_text_edit(crate::text_edit::TextEdit::MoveForward, &grid);
    search.input_str("A\r\nB", &grid);

    assert_eq!(search.query, "你AB🙂好");
    assert_eq!(search.cursor(), "你AB".len());
}

#[test]
fn search_core_deletions_refresh_matches() {
    let mut grid = Grid::new(20, 1);
    for character in "alpha beta".chars() {
        grid.put_char(
            character,
            sonicterm_grid::grid::Color::Default,
            sonicterm_grid::grid::Color::Default,
            CellFlags::empty(),
        );
    }
    let mut search = SearchState::new();
    search.set_query("alpha beta", &grid);
    assert_eq!(search.matches.len(), 1);

    search.apply_text_edit(crate::text_edit::TextEdit::DeletePreviousWord, &grid);

    assert_eq!(search.query, "alpha ");
    assert_eq!(search.cursor(), search.query.len());
    assert_eq!(search.matches.len(), 1, "mutating the query must recompute search matches");
}

#[test]
fn search_caret_movement_does_not_reset_the_current_match() {
    let grid = Grid::new(20, 1);
    let mut search = SearchState::new();
    search.set_query("needle", &grid);
    search.results = state_with_matches().results;
    search.current = Some(1);

    search.apply_text_edit(crate::text_edit::TextEdit::MoveStart, &grid);
    search.apply_text_edit(crate::text_edit::TextEdit::MoveForward, &grid);

    assert_eq!(search.cursor(), 1);
    assert_eq!(search.current, Some(1));
}

#[test]
fn visible_match_range_bounds_to_viewport() {
    // Rows 10, 20, 30 (matches the shared fixture's ordering).
    let search = state_with_matches();
    // Viewport [15, 25) -> only the row-20 match (index 1).
    assert_eq!(search.visible_match_range(15, 10), (1, 2));
    // Viewport [0, 10) -> nothing (row 10 is excluded by the half-open top).
    assert_eq!(search.visible_match_range(0, 10), (0, 0));
    // Viewport covering everything.
    assert_eq!(search.visible_match_range(0, 100), (0, 3));
    // Viewport above all matches.
    assert_eq!(search.visible_match_range(40, 10), (3, 3));
}

#[test]
fn visible_match_range_includes_all_matches_on_a_boundary_row() {
    // Multiple matches on the same row must all fall inside the window —
    // equal-row runs are contiguous because matches are row-sorted.
    let mut search = SearchState::new();
    search.matches = vec![
        MatchRange { row: 5, col_start: 0, col_end: 1 },
        MatchRange { row: 5, col_start: 4, col_end: 6 },
        MatchRange { row: 5, col_start: 9, col_end: 11 },
        MatchRange { row: 99, col_start: 0, col_end: 2 },
    ];
    // Viewport [5, 6) captures all three row-5 matches, not the row-99 one.
    assert_eq!(search.visible_match_range(5, 1), (0, 3));
}

/// A search must not carry its matches onto a different grid.
///
/// Both grids take the same number of writes, so their revisions collide. The grid
/// identity must reject reuse even without a pane notification; explicit invalidation
/// must also force a refresh when the survivor's own revision remains unchanged.
#[test]
fn a_search_pointed_at_a_new_grid_rescans_despite_an_equal_revision() {
    fn grid_with(text: &str) -> Grid {
        let mut grid = Grid::new(20, 1);
        for character in text.chars() {
            grid.put_char(
                character,
                sonicterm_grid::grid::Color::Default,
                sonicterm_grid::grid::Color::Default,
                CellFlags::empty(),
            );
        }
        grid
    }

    // The pane being searched, and the survivor that focus lands on. Same
    // width, same write count, so the counters match.
    let searched = grid_with("alpha");
    let survivor = grid_with("bravo");
    assert_eq!(
        searched.revision(),
        survivor.revision(),
        "test setup: the two grids must collide on revision, or this proves nothing"
    );

    let mut search = SearchState::new();
    search.set_query("alpha", &searched);
    assert_eq!(search.matches.len(), 1, "precondition: the query matches in the searched pane");

    search.next();
    assert!(!search.maybe_refresh_for_revision(&searched));
    assert!(search.maybe_refresh_for_revision(&survivor));
    assert!(search.matches.is_empty());
    assert_eq!((search.current, search.requested_scroll_row), (None, None));
    assert!(!search.maybe_refresh_for_revision(&survivor));

    // The pane-close path also invalidates a binding explicitly.
    search.invalidate_for_new_grid();

    assert!(
        search.maybe_refresh_for_revision(&survivor),
        "invalidation must force the rescan the revision check cannot ask for"
    );
    assert!(
        search.matches.is_empty(),
        "the survivor does not contain the query, so no match may remain highlighted"
    );
}

/// A frame identity built from the query, caret, match count, and current index alone.
fn four_field_hash(search: &SearchState) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    search.query.hash(&mut hash);
    search.cursor().hash(&mut hash);
    search.matches.len().hash(&mut hash);
    search.current.hash(&mut hash);
    hash.finish()
}

/// A regex toggle that moves the only match must change the digest while count and focus stay equal.
#[test]
fn regex_toggle_moving_the_only_match_changes_the_presentation_hash() {
    let grid = grid_with_lines(8, 1, &["aa+"]);
    let mut search = SearchState::new();
    search.set_query("a+", &grid);
    search.anchor_to_viewport(0);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 1, col_end: 3 }]);
    let (legacy, digest) = (four_field_hash(&search), search.presentation_hash(0, grid.rows));

    search.toggle_regex(&grid);
    search.anchor_to_viewport(0);

    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 0, col_end: 2 }]);
    assert_eq!(four_field_hash(&search), legacy, "a four-field identity cannot see the move");
    assert_ne!(search.presentation_hash(0, grid.rows), digest);
}

/// A case toggle that moves the only match must change the digest while count and focus stay equal.
#[test]
fn case_toggle_moving_the_only_match_changes_the_presentation_hash() {
    let grid = grid_with_lines(8, 1, &["Aaa"]);
    let mut search = SearchState::new();
    search.set_query("aa", &grid);
    search.anchor_to_viewport(0);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 0, col_end: 2 }]);
    let (legacy, digest) = (four_field_hash(&search), search.presentation_hash(0, grid.rows));

    search.toggle_case_sensitive(&grid);
    search.anchor_to_viewport(0);

    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 1, col_end: 3 }]);
    assert_eq!(four_field_hash(&search), legacy, "a four-field identity cannot see the move");
    assert_ne!(search.presentation_hash(0, grid.rows), digest);
}

/// Equal counts at different positions are different drawings.
#[test]
fn equal_match_counts_at_different_positions_hash_differently() {
    let first = state_with_matches();
    let mut second = state_with_matches();
    second.matches[1] = MatchRange { row: 20, col_start: 9, col_end: 10 };
    assert_eq!(four_field_hash(&first), four_field_hash(&second));
    assert_ne!(first.presentation_hash(0, 100), second.presentation_hash(0, 100));
}

/// Nothing is cached at refresh: a same-length in-place edit of `matches` changes the digest.
#[test]
fn in_place_same_length_match_edit_after_refresh_changes_the_hash() {
    let grid = grid_with_lines(10, 1, &["ab ab"]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    assert_eq!(search.matches.len(), 2);
    let before = search.presentation_hash(0, grid.rows);
    search.matches[1].col_start += 1;
    search.matches[1].col_end += 1;
    assert_ne!(search.presentation_hash(0, grid.rows), before);
}

/// A replacement state hashes by drawn content, not by instance identity or a counter.
#[test]
fn replacement_search_state_hashes_by_content() {
    let grid = grid_with_lines(10, 1, &["ab ab"]);
    let mut first = SearchState::new();
    first.set_query("ab", &grid);
    let mut replacement = SearchState::new();
    replacement.set_query("ab", &grid);
    assert_eq!(first.presentation_hash(0, 1), replacement.presentation_hash(0, 1));
    replacement.set_query("b", &grid);
    assert_ne!(first.presentation_hash(0, 1), replacement.presentation_hash(0, 1));
}

/// Grid edits, screen switches, and history eviction reach the digest through the matches they move.
#[test]
fn grid_screen_and_eviction_changes_move_the_hash() {
    // Grid edit: overwriting the row shifts the only match one column right.
    let mut grid = grid_with_lines(8, 1, &["ab"]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    search.anchor_to_viewport(0);
    let before = search.presentation_hash(0, grid.rows);
    grid.goto(0, 0);
    write_text(&mut grid, " ab");
    assert!(search.maybe_refresh_for_revision(&grid));
    search.anchor_to_viewport(0);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 1, col_end: 3 }]);
    assert_ne!(search.presentation_hash(0, grid.rows), before);

    // Screen switch: the alternate screen shows the query at another column.
    let mut grid = grid_with_lines(8, 1, &["ab"]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    search.anchor_to_viewport(0);
    let before = search.presentation_hash(0, grid.rows);
    grid.enter_alt_screen();
    write_text(&mut grid, "  ab");
    assert!(search.maybe_refresh_for_revision(&grid));
    search.anchor_to_viewport(0);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 2, col_end: 4 }]);
    assert_ne!(search.presentation_hash(0, grid.rows), before);

    // Eviction: one history row drops, the count stays two, and a four-field identity collides.
    let mut grid = grid_with_lines(8, 2, &["ab", "xab"]);
    grid.set_scrollback_limit(1);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    search.anchor_to_viewport(0);
    let (legacy, before) = (four_field_hash(&search), search.presentation_hash(0, 2));
    for _ in 0..2 {
        grid.carriage_return();
        grid.linefeed();
    }
    write_text(&mut grid, "ab");
    assert!(grid.scrollback_evicted() > 0, "test setup: a history row must be evicted");
    assert!(search.maybe_refresh_for_revision(&grid));
    search.anchor_to_viewport(0);
    assert_eq!(search.matches.len(), 2);
    assert_eq!(four_field_hash(&search), legacy);
    assert_ne!(search.presentation_hash(0, 2), before);
}

/// Moving focus between visible matches, or editing the focused range, changes the digest.
#[test]
fn focused_range_changes_move_the_hash() {
    let mut search = state_with_matches();
    search.current = Some(0);
    let first = search.presentation_hash(0, 100);
    search.current = Some(1);
    assert_ne!(search.presentation_hash(0, 100), first);
    // The focused match is offscreen for this viewport, so only its identity can move the digest.
    let offscreen = search.presentation_hash(25, 10);
    search.matches[1].col_end += 1;
    assert_ne!(search.presentation_hash(25, 10), offscreen);
}

/// Unfocused matches outside the viewport stay out of the digest, keeping its cost bounded.
#[test]
fn presentation_hash_ignores_unfocused_matches_outside_the_viewport() {
    let mut search = state_with_matches();
    search.current = Some(1);
    let before = search.presentation_hash(15, 10);
    search.matches[0].col_end += 1;
    search.matches[2].col_start = 0;
    assert_eq!(search.presentation_hash(15, 10), before);
}

/// The digest is stable for an unchanged state and follows a caret-only move.
#[test]
fn presentation_hash_is_stable_and_tracks_the_caret() {
    let grid = grid_with_lines(8, 1, &["ab"]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    let before = search.presentation_hash(0, 1);
    assert_eq!(search.presentation_hash(0, 1), before);
    search.apply_text_edit(crate::text_edit::TextEdit::MoveStart, &grid);
    assert_ne!(search.presentation_hash(0, 1), before);
}

/// A multi-character key event edits the query and rescans history once, not once per character.
#[test]
fn multi_character_key_text_rescans_once() {
    let grid = grid_with_lines(20, 2, &["abc", "xabcx"]);
    let mut search = SearchState::new();
    search.input_key_text("a\nbc", &grid);
    assert_eq!(search.query, "abc");
    assert_eq!(search.cursor(), 3);
    assert_eq!(search.matches.len(), 2);
    assert_eq!(search.work().full_scans, 1);
    search.input_key_text("\r\n", &grid);
    assert_eq!(search.work().full_scans, 1, "line breaks alone change nothing");

    // Per-character input rescans once per character.
    let mut per_char = SearchState::new();
    for character in "abc".chars() {
        per_char.input_char(character, &grid);
    }
    assert_eq!(per_char.matches, search.matches);
    assert_eq!(per_char.work().full_scans, 3);
}

/// The same retained history separates work on the old matcher from work on its replacement.
/// A full independent scan checks the result order; revision-only and caret-only retain focus.
#[test]
fn seeded_history_separates_revision_edit_and_caret_work() {
    let lines: Vec<_> = (0..256)
        .map(|row| match row % 4 {
            0 => "NEEDLE needle",
            1 => "need",
            _ => "other",
        })
        .collect();
    for (revise, edit) in [(false, true), (true, false), (true, true), (false, false)] {
        let mut grid = grid_with_lines(20, 4, &lines);
        assert_eq!(grid.scrollback_len(), 252);
        let mut search = SearchState::new();
        search.bind_pane(7);
        search.set_query("need", &grid);
        search.anchor_to_viewport(12);
        let focus = search.current_match().unwrap();
        assert_eq!((focus.row, focus.col_start), (12, 0));
        if revise {
            grid.carriage_return();
            write_text(&mut grid, "needle");
        }
        let before = search.work();
        assert_eq!(search.maybe_refresh_for_revision(&grid), revise);
        let prepared = search.work();
        assert_eq!(prepared.full_scans - before.full_scans, 0);
        assert_eq!(prepared.rows_scanned - before.rows_scanned, u64::from(revise));
        assert_eq!(search.current_match(), Some(focus));
        if edit {
            search.input_str("le", &grid);
            assert_eq!(search.current, None);
            search.anchor_to_viewport(12);
        } else {
            search.apply_text_edit(TextEdit::MoveBackward, &grid);
            assert_eq!(search.current_match(), Some(focus));
        }
        let applied = search.work();
        // Two rows per group contain the prefix, regardless of hit count. A revision adds
        // the last row to that set before the edit; a caret move never runs the matcher.
        let candidates = 128 + u64::from(revise);
        assert_eq!(applied.full_scans, prepared.full_scans);
        assert_eq!(applied.rows_scanned - prepared.rows_scanned, if edit { candidates } else { 0 });
        assert_eq!(applied.matcher_builds - prepared.matcher_builds, u64::from(edit));
        assert_eq!(
            search.matches,
            find_in_grid(&grid, if edit { "needle" } else { "need" }, false)
        );
        assert_eq!(search.current_match().unwrap().row, 12);
        assert_eq!(search.requested_scroll_row, None);
    }
}

/// Dense matches shift on every eviction, but only the appended row needs a matcher pass.
/// The ejected row was already scanned, so only live stamps are visited. Compare every
/// intermediate result, including the surviving focus, with a full scan.
#[test]
fn dense_evictions_separate_stamp_visits_from_matches_and_rows() {
    for mode in [SearchMode::Substring, SearchMode::Regex] {
        let mut grid = grid_with_lines(20, 4, &["界a 界a"; 68]);
        grid.set_scrollback_limit(64);
        let mut search = SearchState { mode, ..SearchState::new() };
        search.set_query("界a", &grid);
        search.anchor_to_viewport(64);
        let before = search.work();
        for step in 1..=12u64 {
            grid.carriage_return();
            grid.linefeed();
            write_text(&mut grid, "界a 界a");
            assert!(search.maybe_refresh_for_revision(&grid));
            let full = match mode {
                SearchMode::Substring => find_in_grid(&grid, "界a", false),
                SearchMode::Regex => find_regex_in_grid(&grid, "界a", false).unwrap(),
            };
            assert_eq!(search.matches, full);
            assert_eq!(search.current_match(), Some(full[(64 - step as usize) * 2]));
            assert_eq!(grid.scrollback_evicted(), step);
            assert_eq!(search.work().full_scans, before.full_scans);
            assert_eq!(search.work().rows_scanned - before.rows_scanned, step);
            assert_eq!(search.work().rebased_matches - before.rebased_matches, step * 136);
            assert!(!search.maybe_refresh_for_revision(&grid));
            assert_eq!(search.stamp_checks(), step * 4);
        }
    }
}

/// Streaming refresh stays equal to a full rescan through edits, scrolls, eviction, and clears.
#[test]
fn incremental_refresh_matches_a_full_rescan_while_streaming() {
    let steps: [(&str, fn(&mut Grid)); 10] = [
        ("new line", |grid| {
            grid.carriage_return();
            grid.linefeed();
            write_text(grid, "zab");
        }),
        ("cursor only", |grid| grid.goto(0, 3)),
        ("overwrite", |grid| {
            grid.goto(1, 0);
            write_text(grid, "ab ab");
        }),
        ("erase line", |grid| {
            grid.goto(2, 0);
            grid.erase_line();
        }),
        ("scroll and evict", |grid| {
            for _ in 0..9 {
                grid.goto(3, 0);
                grid.carriage_return();
                grid.linefeed();
                write_text(grid, "ab");
            }
        }),
        ("scroll down", |grid| grid.scroll_down(1)),
        ("region scroll", |grid| grid.scroll_region_up(1, 2, 1)),
        ("insert cells", |grid| grid.insert_cells(3, 0, 2)),
        ("delete cells", |grid| grid.delete_cells(3, 0, 1)),
        ("clear history", |grid| grid.clear_scrollback()),
    ];
    for mode in [SearchMode::Substring, SearchMode::Regex] {
        let mut grid = grid_with_lines(12, 4, &["ab", "xxab"]);
        grid.set_scrollback_limit(6);
        let mut search = SearchState { mode, ..SearchState::new() };
        search.set_query("ab", &grid);
        let full_scans = search.work().full_scans;
        for (name, step) in steps {
            step(&mut grid);
            search.maybe_refresh_for_revision(&grid);
            let expected = match mode {
                SearchMode::Substring => find_in_grid(&grid, "ab", false),
                SearchMode::Regex => find_regex_in_grid(&grid, "ab", false).unwrap(),
            };
            assert_eq!(search.matches, expected, "{mode:?} after {name}");
        }
        assert!(grid.scrollback_evicted() > 0, "test setup: history must be evicted");
        assert_eq!(search.work().full_scans, full_scans, "streaming never rescans all history");
    }
}

/// Cursor-only revisions rescan no row and keep focus; pane and screen changes rescan everything.
#[test]
fn cursor_only_revisions_rescan_nothing_and_identity_changes_rescan_all() {
    let mut grid = grid_with_lines(10, 4, &["ab", "xab"]);
    let mut search = SearchState::new();
    search.bind_pane(1);
    search.set_query("ab", &grid);
    search.anchor_to_viewport(0);
    search.next();
    let focused = search.current_match();
    let (rows, full_scans) = (search.work().rows_scanned, search.work().full_scans);
    let revision = grid.revision();
    grid.goto(3, 5);
    assert_ne!(grid.revision(), revision, "test setup: cursor motion must bump the revision");
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().rows_scanned, rows, "no row content changed");
    assert_eq!(search.current_match(), focused);

    search.bind_pane(2);
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().full_scans, full_scans + 1);
    assert_eq!(search.current, None);

    grid.enter_alt_screen();
    write_text(&mut grid, " ab");
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().full_scans, full_scans + 2);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 1, col_end: 3 }]);
}

/// Alternate-screen evictions trim only the saved primary's history and never rebase matches.
#[test]
fn alternate_screen_eviction_of_primary_history_keeps_its_matches() {
    let mut grid = grid_with_lines(10, 3, &["1", "2", "3", "4", "5"]);
    assert_eq!(grid.scrollback_len(), 2, "test setup: the primary screen keeps history");
    grid.enter_alt_screen();
    write_text(&mut grid, " ab");
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 1, col_end: 3 }]);
    let evicted = grid.scrollback_evicted();
    grid.set_scrollback_limit(0);
    assert!(grid.scrollback_evicted() > evicted, "test setup: the saved primary loses history");
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 1, col_end: 3 }]);
}

/// Only a revision that evicts history rebases retained matches; other revisions walk none.
#[test]
fn only_evicting_revisions_rebase_retained_matches() {
    let mut grid = grid_with_lines(10, 2, &["ab", "ab"]);
    grid.set_scrollback_limit(3);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    let full_scans = search.work().full_scans;

    // A cursor move changes no content and evicts nothing.
    grid.goto(0, 5);
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().rebased_matches, 0, "a cursor move must not walk the matches");

    // Scrolling a row into history evicts nothing while history is below its limit.
    grid.goto(1, 0);
    grid.carriage_return();
    grid.linefeed();
    write_text(&mut grid, "ab");
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().rebased_matches, 0, "no row left history");
    assert_eq!(search.matches.len(), 3);

    // Three more lines fill history and evict one row, which rebases the three retained matches.
    for _ in 0..3 {
        grid.carriage_return();
        grid.linefeed();
        write_text(&mut grid, "ab");
    }
    assert_eq!(grid.scrollback_evicted(), 1, "test setup: exactly one history row is evicted");
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().rebased_matches, 3);
    assert_eq!(search.matches, find_in_grid(&grid, "ab", false));
    assert_eq!(search.work().full_scans, full_scans, "every revision refreshed incrementally");
}

/// A line replaced through `row_mut` and scrolled into history is rescanned, not left stale.
#[test]
fn a_replaced_line_scrolled_into_history_is_rescanned() {
    let mut grid = Grid::new(4, 2);
    write_text(&mut grid, "a");
    let mut search = SearchState::new();
    search.set_query("a", &grid);
    assert_eq!(search.matches, vec![MatchRange { row: 0, col_start: 0, col_end: 1 }]);
    *grid.row_mut(0) = Row::from_flat(vec![Cell::default(); 4]);
    grid.scroll_up(1);
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.matches, find_in_grid(&grid, "a", false));
    assert!(search.matches.is_empty(), "the replaced line no longer holds the query");
}

/// The matcher compiles once per query, mode, or case change and is reused by rescans.
#[test]
fn matcher_compiles_once_per_query_mode_or_case() {
    let mut grid = grid_with_lines(12, 2, &["ab"]);
    let mut search = SearchState { mode: SearchMode::Regex, ..SearchState::new() };
    search.set_query("a.", &grid);
    assert_eq!(search.work().matcher_builds, 1);
    for _ in 0..3 {
        write_text(&mut grid, " ab");
        assert!(search.maybe_refresh_for_revision(&grid));
    }
    search.invalidate_for_new_grid();
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.work().matcher_builds, 1, "rescans with unchanged settings reuse it");
    search.toggle_case_sensitive(&grid);
    search.toggle_regex(&grid);
    assert_eq!(search.work().matcher_builds, 3);
    search.set_query("a.", &grid);
    assert_eq!(search.work().matcher_builds, 3, "an unchanged query reuses the matcher");
}

/// Selection-only movement never rescans history, refocuses a match, or requests a scroll.
#[test]
fn search_selection_movement_does_not_rescan_or_refocus() {
    let grid = grid_with_lines(20, 2, &["abc", "xabcx"]);
    let mut search = SearchState::new();
    search.set_query("abc", &grid);
    search.next();
    search.requested_scroll_row = None;
    let (work, matches, current) = (search.work(), search.matches.clone(), search.current);

    search.select_all();
    assert_eq!(search.selected_text(), Some("abc"));
    search.set_cursor(1);
    search.extend_to(3);
    search.apply_text_edit_extending(TextEdit::MoveBackward, &grid);
    search.apply_text_edit_extending(TextEdit::MoveStart, &grid);
    assert_eq!(search.selected_text(), Some("a"), "the anchor stays at 1 through reversal");
    search.apply_text_edit(TextEdit::MoveForward, &grid);
    assert_eq!((search.cursor(), search.selected_range()), (1, None), "collapse to range end");

    assert_eq!(search.work(), work, "no scan work was done");
    assert_eq!((search.matches.clone(), search.current), (matches, current));
    assert_eq!(search.requested_scroll_row, None);
}

/// A query replaced through the public field renormalizes a stale caret and anchor.
#[test]
fn externally_replaced_query_normalizes_the_stale_selection() {
    let grid = Grid::new(10, 1);
    let mut search = SearchState::new();
    search.set_query("hello world", &grid);
    search.set_cursor(8);
    search.extend_to(2);
    search.query = "你".to_string();
    assert_eq!(search.cursor(), 0, "offset 2 lies inside 你 and snaps back");
    assert_eq!(search.selected_range(), Some(0.."你".len()), "offset 8 clamps to the end");
    assert_eq!(search.selected_text(), Some("你"));
    let _ = search.presentation_hash(0, 1);
    search.query.clear();
    assert_eq!((search.cursor(), search.selected_range(), search.selected_text()), (0, None, None));
    search.input_char('a', &grid);
    assert_eq!((search.query.as_str(), search.cursor()), ("a", 1));
}

/// A supported query reseed clears the selection even when the text is unchanged.
#[test]
fn query_reseed_clears_existing_selection() {
    let grid = Grid::new(10, 1);
    let mut search = SearchState::new();
    for replacement in ["new", "abcdef", ""] {
        search.set_query("abcdef", &grid);
        search.select_all();
        assert_eq!(search.selected_text(), Some("abcdef"));
        search.set_query(replacement, &grid);
        assert_eq!(search.cursor(), replacement.len());
        assert_eq!(search.selected_range(), None);
        assert_eq!(search.selected_text(), None);
    }
}

/// Whole-string input replaces the selection once with one rescan; filtered-empty input keeps it.
#[test]
fn search_input_replaces_the_selection_once() {
    let grid = grid_with_lines(20, 2, &["abc", "xabcx"]);
    let mut search = SearchState::new();
    search.set_query("zzabc", &grid);
    search.set_cursor(0);
    search.extend_to(2);
    let scans = search.work().full_scans;

    search.input_str("\u{7}\r\n", &grid);
    search.input_key_text("\r\n", &grid);
    search.input_char('\n', &grid);
    assert_eq!(search.selected_text(), Some("zz"), "rejected input keeps the selection");
    assert_eq!(search.work().full_scans, scans);

    search.input_key_text("x\ny", &grid);
    assert_eq!((search.query.as_str(), search.cursor()), ("xyabc", 2));
    assert_eq!(search.selected_range(), None);
    assert_eq!(search.work().full_scans, scans + 1, "one replacement rescans once");

    search.set_cursor(0);
    search.extend_to(2);
    search.input_str("\t", &grid);
    assert_eq!(search.selected_text(), Some("xy"));
    search.input_char('a', &grid);
    assert_eq!(search.query, "aabc");
    search.select_all();
    search.input_str("a\u{1b}bc", &grid);
    assert_eq!(search.query, "abc");
    assert_eq!(search.matches.len(), 2);
}

/// Deleting a selection removes it once and rescans; the same caret with another anchor repaints.
#[test]
fn search_selection_deletion_rescans_and_anchor_changes_the_hash() {
    let grid = grid_with_lines(20, 2, &["abc", "xabcx"]);
    let mut search = SearchState::new();
    search.set_query("zzabc", &grid);
    assert!(search.matches.is_empty(), "test setup: the prefix hides every match");
    search.set_cursor(2);
    let collapsed = search.presentation_hash(0, 2);
    search.set_cursor(0);
    search.extend_to(2);
    let from_start = search.presentation_hash(0, 2);
    search.set_cursor(4);
    search.extend_to(2);
    let from_end = search.presentation_hash(0, 2);
    assert_ne!(collapsed, from_start);
    assert_ne!(from_start, from_end);

    search.set_cursor(0);
    search.extend_to(2);
    search.apply_text_edit(TextEdit::DeleteToEnd, &grid);
    assert_eq!((search.query.as_str(), search.cursor()), ("abc", 0));
    assert_eq!(search.matches.len(), 2, "the deletion rescanned");
}

/// Measurement harness, not a gate: prints per-refresh cost while output streams with search
/// open. It uses only the query and revision-refresh APIs, so the same body can measure
/// another build on the same host for comparison.
#[test]
#[ignore = "measurement: run with --ignored --nocapture in release mode"]
fn measure_streaming_refresh_cost() {
    const COLS: u16 = 200;
    const FRAMES: u32 = 50;
    for requested in [1_000_usize, usize::MAX] {
        let mut grid = Grid::new(COLS, 50);
        grid.set_scrollback_limit(requested);
        let line = "a".repeat(usize::from(COLS) - 1);
        for _ in 0..6_000 {
            grid.carriage_return();
            grid.linefeed();
            write_text(&mut grid, &line);
        }
        let mut search = SearchState::new();
        search.set_query("a", &grid);
        let mut total = std::time::Duration::ZERO;
        for _ in 0..FRAMES {
            grid.carriage_return();
            grid.linefeed();
            write_text(&mut grid, &line);
            let started = std::time::Instant::now();
            search.maybe_refresh_for_revision(&grid);
            total += started.elapsed();
        }
        println!(
            "requested={requested} retained_rows={} matches={} mean_refresh_us={:.1}",
            grid.scrollback_len() + usize::from(grid.rows),
            search.matches.len(),
            total.as_secs_f64() * 1e6 / f64::from(FRAMES),
        );
    }
}

/// Write `text` at the cursor through the normal `put_char` path.
pub(super) fn write_text(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
}

/// Build a grid whose rows hold `lines`, separated by CR LF like shell output.
pub(super) fn grid_with_lines(cols: u16, rows: u16, lines: &[&str]) -> Grid {
    let mut grid = Grid::new(cols, rows);
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            grid.carriage_return();
            grid.linefeed();
        }
        write_text(&mut grid, line);
    }
    grid
}

#[cfg(test)]
#[path = "search_tests_ceiling_tests.rs"]
mod search_tests_ceiling_tests;
