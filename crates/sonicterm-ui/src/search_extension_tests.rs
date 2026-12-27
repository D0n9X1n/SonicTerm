//! Query refinements must agree with a fresh document scan, including focus and cell spans.

use super::search_tests::{grid_with_lines, write_text};
use super::*;

/// These stateless entry points always scan the document. Never derive expected rows from
/// the edited state's matches, cached matcher, incremental refresh or viewport partition.
fn check_full_scan(search: &SearchState, grid: &Grid, query: &str) {
    let result = match search.mode {
        SearchMode::Substring => Ok(find_in_grid(grid, query, search.case_sensitive)),
        SearchMode::Regex => find_regex_in_grid(grid, query, search.case_sensitive),
    };
    assert_eq!(search.query, query);
    assert_eq!(search.regex_error.as_ref(), result.as_ref().err(), "{query:?}");
    let expected = result.unwrap_or_default();
    assert_eq!(search.matches, expected, "{query:?}");
    assert_eq!(search.scrollback_len as usize, grid.scrollback_len());
    assert_eq!(search.visible_rows, grid.rows);
    assert_eq!(search.last_revision, grid.revision());
    assert_eq!((search.current, search.requested_scroll_row), (None, None));
    // The app refocuses after an edit. Check the absolute index, including views between
    // matching rows and a view entirely below the last hit, without requesting a scroll.
    let mut focused = search.clone();
    for top in 0..=grid.scrollback_len() as u64 + u64::from(grid.rows) {
        let index = expected
            .iter()
            .position(|hit| u64::from(hit.end_row) >= top)
            .or_else(|| expected.len().checked_sub(1));
        focused.anchor_to_viewport(top);
        assert_eq!(focused.current, index, "{query:?} at {top}");
        assert_eq!(focused.current_match(), index.map(|position| expected[position]));
        assert_eq!(focused.requested_scroll_row, None);
    }
}

/// Worker output removes a candidate, introduces another, and evicts a row while the UI
/// navigates. Adoption must share the new scan and rebase the field's focus, not the seed's.
#[test]
fn adopted_worker_candidates_drive_the_next_literal_extension() {
    let mut grid = grid_with_lines(12, 3, &["drop", "aaab", "aaaa", "none", "aab"]);
    grid.set_scrollback_limit(2);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.set_query("aa", &grid);
    let initial = field.clone();
    let mut worker = field.clone();
    let epoch = field.query_epoch();
    assert_ne!(epoch, 0);
    assert_eq!(worker.matches.as_ptr(), field.matches.as_ptr());
    assert_eq!(worker.candidate_rows.as_ptr(), field.candidate_rows.as_ptr());
    assert!(std::sync::Arc::ptr_eq(
        worker.matcher.as_ref().unwrap(),
        field.matcher.as_ref().unwrap()
    ));
    assert_eq!(initial.candidate_rows.as_slice(), &[1, 2, 4]);
    let original = find_in_grid(&grid, "aa", false);
    grid.goto(0, 0);
    write_text(&mut grid, "none");
    grid.scroll_up(1);
    grid.goto(2, 0);
    write_text(&mut grid, "aaab");
    assert_eq!(grid.scrollback_evicted(), 1);
    assert!(worker.maybe_refresh_for_revision(&grid));
    assert_eq!(worker.query_epoch(), epoch);
    assert_eq!(worker.candidate_rows.as_slice(), &[0, 3, 4]);
    assert_eq!(worker.matches, find_in_grid(&grid, "aa", false));
    field.prev();
    assert_eq!(field.current_match().unwrap().row, 4);
    assert!(field.adopt_prepared(&worker, 0));
    assert_eq!(field.current_match().unwrap().row, 3);
    assert_eq!(field.requested_scroll_row, None);
    assert_eq!(field.query_epoch(), epoch);
    assert_eq!(field.matches.as_ptr(), worker.matches.as_ptr());
    assert_eq!(field.candidate_rows.as_ptr(), worker.candidate_rows.as_ptr());
    assert!(std::sync::Arc::ptr_eq(
        field.matcher.as_ref().unwrap(),
        initial.matcher.as_ref().unwrap()
    ));
    let before = worker.work();
    assert_eq!(field.work(), before);
    assert_eq!(field.stamp_checks(), worker.stamp_checks());
    field.input_char('b', &grid);
    check_full_scan(&field, &grid, "aab");
    assert_eq!(field.work().rows_scanned - before.rows_scanned, 3);
    assert_eq!(field.work().full_scans, before.full_scans);
    assert_ne!(field.query_epoch(), epoch);
    assert!(!field.adopt_prepared(&worker, 0));
    assert_eq!(worker.matches, find_in_grid(&grid, "aa", false));
    assert_eq!(worker.candidate_rows.as_slice(), &[0, 3, 4]);
    assert_eq!(initial.matches, original);
    assert_eq!(initial.candidate_rows.as_slice(), &[1, 2, 4]);
}

/// Output advances the prepared empty query's grid stamp, not its edit epoch or scan work.
/// Compare the Arcs themselves: unrelated empty vectors can have the same data pointer.
#[test]
fn empty_query_refresh_shares_both_stores_and_advances_only_the_worker_stamp() {
    let mut grid = grid_with_lines(12, 2, &["first", "second"]);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.set_query("", &grid);
    let seed = field.clone();
    let stamp = seed.scanned.unwrap();
    let epoch = seed.query_epoch();
    assert_ne!(epoch, 0);
    grid.scroll_up(1);
    grid.goto(1, 0);
    write_text(&mut grid, "third");

    let mut worker = seed.clone();
    assert!(worker.maybe_refresh_for_revision(&grid));
    check_full_scan(&worker, &grid, "");
    assert!(worker.candidate_rows.is_empty());
    assert_eq!(worker.query_epoch(), epoch);
    assert_eq!(worker.work(), seed.work());
    assert_eq!(worker.stamp_checks(), seed.stamp_checks());
    assert_eq!(worker.scanned.unwrap().content_seq, grid.content_seq());
    assert_eq!(worker.scanned.unwrap().history, 1);
    assert!(!worker.maybe_refresh_for_revision(&grid));
    assert!(Arc::ptr_eq(&worker.results, &seed.results));
    assert!(Arc::ptr_eq(&worker.candidate_rows, &seed.candidate_rows));
    assert!(field.adopt_prepared(&worker, 0));
    assert!(!field.adopt_prepared(&seed, 0));
    assert_eq!(field.scanned, worker.scanned);
    assert_eq!(seed.scanned, Some(stamp));
    assert_ne!(seed.last_revision, grid.revision());
    assert_eq!(seed.scrollback_len, 0);
}

/// Clearing an edit must discard real hits and private candidates independently, even if
/// public edits hid every hit. A retained worker still owns the original ranges and focus.
#[test]
fn empty_query_edit_clears_both_stores_without_mutating_the_retained_seed() {
    let grid = grid_with_lines(12, 2, &["hit", "miss", "hit"]);
    let mut seed = SearchState::new();
    seed.set_query("hit", &grid);
    seed.next();
    let original = find_in_grid(&grid, "hit", false);
    for clear_public in [false, true] {
        let mut field = seed.clone();
        if clear_public {
            field.matches.clear();
        }
        field.set_query("", &grid);
        check_full_scan(&field, &grid, "");
        assert!(field.candidate_rows.is_empty());
        assert_ne!(field.query_epoch(), seed.query_epoch());
        assert!(!field.adopt_prepared(&seed, 0));
    }
    assert_eq!(seed.matches, original);
    assert_eq!(seed.candidate_rows.as_slice(), &[0, 2]);
    assert_eq!((seed.current, seed.requested_scroll_row), (Some(0), Some(0)));
}

/// A caller can add a public match without a private candidate. Empty-query refresh must
/// discard that range and its focus without modifying the caller's retained snapshot.
#[test]
fn empty_query_refresh_discards_public_hits_without_candidates() {
    let mut grid = grid_with_lines(12, 2, &["hit"]);
    let mut field = SearchState::new();
    field.set_query("", &grid);
    let hit = MatchRange::on_row(0, 0, 3);
    field.matches.push(hit);
    field.next();
    let seed = field.clone();
    assert!(seed.candidate_rows.is_empty());
    write_text(&mut grid, "!");
    assert!(field.maybe_refresh_for_revision(&grid));
    check_full_scan(&field, &grid, "");
    assert!(field.candidate_rows.is_empty());
    assert_eq!(field.work(), seed.work());
    assert_eq!(field.query_epoch(), seed.query_epoch());
    assert_eq!(seed.matches, [hit]);
    assert_eq!(seed.current_match(), Some(hit));
}

/// A cursor-only worker refresh and public match edits must not copy the private candidate
/// list. Narrowing a shared dense seed must release both large buffers only on the new field.
#[test]
fn shared_seed_stays_stable_across_public_mutation_and_narrowing() {
    let mut lines = vec!["aaaaaaaa"; 256];
    lines.extend(["ab", "none"]);
    let mut grid = grid_with_lines(12, 3, &lines);
    let mut field = SearchState::new();
    field.bind_pane(7);
    field.set_query("a", &grid);
    let seed = field.clone();
    let mut worker = seed.clone();
    grid.goto(0, 0);
    assert!(worker.maybe_refresh_for_revision(&grid));
    assert_eq!(worker.matches.as_ptr(), seed.matches.as_ptr());
    assert_eq!(worker.candidate_rows.as_ptr(), seed.candidate_rows.as_ptr());
    assert!(field.adopt_prepared(&worker, 0));
    let mut edited = field.clone();
    edited.matches.clear();
    assert_eq!(edited.candidate_rows.as_ptr(), seed.candidate_rows.as_ptr());
    for mut branch in [field, edited] {
        let before = branch.work();
        branch.input_char('b', &grid);
        check_full_scan(&branch, &grid, "ab");
        assert_eq!(branch.work().rows_scanned - before.rows_scanned, 257);
        assert_eq!(branch.candidate_rows.as_slice(), &[256]);
        assert!(branch.candidate_rows.capacity() <= 2);
        assert!(branch.matches.capacity() <= 2);
        branch.set_query("none", &grid);
        check_full_scan(&branch, &grid, "none");
        assert_eq!(branch.candidate_rows.as_slice(), &[257]);
    }
    assert_eq!(seed.matches.len(), 256 * 8 + 1);
    assert_eq!(seed.candidate_rows.len(), 257);
    assert_eq!(worker.matches.as_ptr(), seed.matches.as_ptr());
    assert_eq!(worker.candidate_rows.as_ptr(), seed.candidate_rows.as_ptr());
}

/// A shorter non-overlapping hit can hide a later start: `aa` matches at zero in `aaab`,
/// while `aab` matches at one. Recheck the entire candidate row, once even with many hits.
#[test]
fn overlapping_starts_and_duplicate_hits_visit_each_candidate_row_once() {
    let grid = grid_with_lines(16, 3, &["aaab", "other", "aaaaaa", "aab aab", "none", "zaaab"]);
    let mut search = SearchState::new();
    search.set_query("aa", &grid);
    assert_eq!(search.matches.len(), 7);
    search.prev();
    assert_eq!(search.requested_scroll_row, Some(5));
    let before = search.work();
    search.input_char('b', &grid);
    check_full_scan(&search, &grid, "aab");
    assert_eq!(
        search.matches,
        [
            MatchRange::on_row(0, 1, 4),
            MatchRange::on_row(3, 0, 3),
            MatchRange::on_row(3, 4, 7),
            MatchRange::on_row(5, 2, 5),
        ]
    );
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 4);
    assert_eq!(search.work().full_scans, before.full_scans);
    assert_eq!(search.work().matcher_builds, before.matcher_builds + 1);
    assert_eq!(search.stamp_checks(), 0);
}

/// Distinct candidate rows shrink after each accepted extension. Once none remain, another
/// character needs no row reads, but deleting back into a matching prefix must find hits again.
#[test]
fn sparse_history_refinements_stop_scanning_at_an_empty_candidate_set() {
    let mut grid = Grid::new(24, 4);
    grid.set_scrollback_limit(2048);
    for row in 0..2048 {
        if row != 0 {
            grid.carriage_return();
            grid.linefeed();
        }
        let text = match row {
            1 => "NEED need",
            1000 => "needle needle",
            2047 => "needles",
            _ => "other",
        };
        write_text(&mut grid, text);
    }
    assert_eq!(grid.scrollback_len(), 2044);
    let mut search = SearchState::new();
    search.bind_pane(7);
    search.set_query("need", &grid);
    let initial = search.work();
    assert_eq!((initial.full_scans, initial.rows_scanned), (1, 2048));
    for (suffix, query, rows) in
        [("l\ne", "needle", 3), ("s", "needles", 2), ("!", "needles!", 1), ("?", "needles!?", 0)]
    {
        let before = search.work();
        search.input_key_text(suffix, &grid);
        check_full_scan(&search, &grid, query);
        let after = search.work();
        assert_eq!(after.rows_scanned - before.rows_scanned, rows, "{query}");
        assert_eq!(after.full_scans, initial.full_scans);
        assert_eq!(after.matcher_builds, before.matcher_builds + 1);
        assert_eq!(search.stamp_checks(), 0);
        assert_eq!(after.comparisons == before.comparisons, rows == 0);
    }
    search.backspace(&grid);
    search.backspace(&grid);
    check_full_scan(&search, &grid, "needles");
    assert_eq!(search.matches[0].row, 2047);
}

/// A range that crosses the end of a repeated run must map to the same highlighted and copied cells
/// in either compact history form: runs for a styled row, codes for a plain one. The wide
/// continuation occupies one column.
#[test]
fn cold_history_eject_preserves_literal_regex_and_selection_columns() {
    let text = format!("{}界", "a".repeat(32));
    let expected = [MatchRange::on_row(0, 30, 34)];
    let plain = grid_with_lines(80, 2, &[&text, "other", "last"]);
    let mut styled = Grid::new(80, 2);
    for character in text.chars() {
        styled.put_char(
            character,
            sonicterm_grid::grid::Color::Indexed(2),
            sonicterm_grid::grid::Color::Default,
            CellFlags::empty(),
        );
    }
    styled.scroll_up(1);
    assert!(styled.scrollback_row(0).unwrap().is_clustered());
    assert!(matches!(
        plain.scrollback_row(0).unwrap().storage(),
        sonicterm_grid::line::LineStorage::Packed { .. }
    ));
    for grid in [plain, styled] {
        assert_eq!(find_in_grid(&grid, "aa界", true), expected);
        assert_eq!(find_regex_in_grid(&grid, "a{2}界", true).unwrap(), expected);
        let mut search = SearchState::new();
        search.set_query("aa", &grid);
        search.input_char('界', &grid);
        check_full_scan(&search, &grid, "aa界");
        assert_eq!(search.matches, expected);
        let mut selection = crate::selection::Selection::new(0, 30);
        selection.extend(0, 33);
        assert_eq!(selection.as_text(&grid), "aa界");
    }
}

/// Lowercasing a dotted capital I expands to two scalars. The hit still starts in one
/// lead cell and includes both columns of the final wide glyph, including in history.
#[test]
fn folded_extension_maps_combining_clusters_and_wide_leads_to_grid_columns() {
    let grid = grid_with_lines(12, 2, &["xİ界", "other", "i\u{307}界", "ix"]);
    let mut search = SearchState::new();
    search.set_query("i", &grid);
    let before = search.work();
    search.input_str("\u{307}\r界", &grid);
    check_full_scan(&search, &grid, "i\u{307}界");
    assert_eq!(search.matches, [MatchRange::on_row(0, 1, 4), MatchRange::on_row(2, 0, 3),]);
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 3);
    assert_eq!(search.work().full_scans, before.full_scans);
}

/// Appending a mark can change the NFC prefix itself. Rows without an unaccented `e` are
/// still candidates for `é`; the empty prefix result is not proof that the extension is empty.
#[test]
fn normalization_that_rewrites_the_prefix_finds_previously_impossible_rows() {
    let grid = grid_with_lines(10, 3, &["é", "xE\u{301}", "plain"]);
    for sensitive in [false, true] {
        let mut search = SearchState { case_sensitive: sensitive, ..SearchState::new() };
        search.set_query("e", &grid);
        assert!(search.matches.is_empty());
        let before = search.work();
        search.input_char('\u{301}', &grid);
        check_full_scan(&search, &grid, "e\u{301}");
        assert_eq!(search.matches.len(), if sensitive { 1 } else { 2 });
        assert_eq!(search.work().rows_scanned - before.rows_scanned, 3);
        assert_eq!(search.work().full_scans, before.full_scans + 1);
    }
}

/// A soft wrap joins rows for search as it does for copying, so an extension can match across it
/// and again on the continuation. Only the prefix's wrapped line is read again.
#[test]
fn wrapped_history_preserves_absolute_rows_and_joins_a_split_match() {
    let grid = grid_with_lines(6, 2, &["xxxxaabaab", "other", "none"]);
    assert!(grid.row_at_abs(1).unwrap().soft_wrapped_from_previous());
    let mut search = SearchState::new();
    search.set_query("aa", &grid);
    let before = search.work();
    search.input_str("b", &grid);
    check_full_scan(&search, &grid, "aab");
    let split = MatchRange { row: 0, col_start: 4, end_row: 1, col_end: 1 };
    assert_eq!(search.matches, [split, MatchRange::on_row(1, 1, 4)]);
    assert!(search.is_in_scrollback(&search.matches[1]));
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 2);
}

/// Regex extension can introduce alternatives, repair a compile error, or turn a zero-width
/// assertion into a consuming match. None of those cases can use literal candidate rows.
#[test]
fn regex_invalid_and_zero_width_prefixes_do_not_exclude_later_hits() {
    let grid = grid_with_lines(12, 3, &["cat", "dog", "plain"]);
    for (prefix, suffix, query) in
        [("cat", "|dog", "cat|dog"), ("[", "d]", "[d]"), ("^", "dog", "^dog")]
    {
        let mut search = SearchState { mode: SearchMode::Regex, ..SearchState::new() };
        search.set_query(prefix, &grid);
        check_full_scan(&search, &grid, prefix);
        let before = search.work();
        search.input_str(suffix, &grid);
        check_full_scan(&search, &grid, query);
        assert!(search.matches.iter().any(|hit| hit.row == 1));
        assert_eq!(search.work().full_scans, before.full_scans + 1);
        assert_eq!(search.work().rows_scanned - before.rows_scanned, 3);
        search.input_char('[', &grid);
        check_full_scan(&search, &grid, &format!("{query}["));
        assert!(search.regex_error.is_some());
        assert_eq!(search.work().rows_scanned - before.rows_scanned, 3);
    }
}

/// A shorter needle, an interior insertion, a selection replacement and a new case policy
/// can each admit a row that an earlier query rejected. Caret motion alone keeps focus.
#[test]
fn editing_and_case_changes_restore_rows_outside_the_prior_candidates() {
    let grid = grid_with_lines(12, 3, &["ab", "aXb", "AYb", "aYb", "other"]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    search.next();
    let focused = search.current_match();
    let before = search.work();
    search.apply_text_edit(TextEdit::MoveBackward, &grid);
    assert_eq!(search.current_match(), focused);
    assert_eq!(search.work(), before);
    search.input_char('X', &grid);
    check_full_scan(&search, &grid, "aXb");
    assert_eq!(search.matches[0].row, 1);
    search.set_cursor(1);
    search.extend_to(2);
    search.input_str("Y", &grid);
    check_full_scan(&search, &grid, "aYb");
    assert_eq!(search.matches.len(), 2);
    search.toggle_case_sensitive(&grid);
    check_full_scan(&search, &grid, "aYb");
    assert_eq!(search.matches[0].row, 3);
    search.backspace(&grid);
    check_full_scan(&search, &grid, "ab");
    assert_eq!(search.matches[0].row, 0);
    search.toggle_regex(&grid);
    // Backspace left the caret between the two letters; append the regex anchor at the end.
    search.set_cursor(search.query.len());
    search.input_char('$', &grid);
    check_full_scan(&search, &grid, "ab$");
    search.toggle_regex(&grid);
    check_full_scan(&search, &grid, "ab$");
}

/// A refreshed stream may refine immediately, but editing against a stale document must
/// discover new candidates even when the old query had no hits or history kept its length.
#[test]
fn stale_rows_eviction_resize_and_screen_switch_match_an_unconditional_scan() {
    for change in ["overwrite", "evict", "resize", "alternate"] {
        let mut grid = grid_with_lines(12, 3, &["other", "plain", "other", "plain"]);
        grid.set_scrollback_limit(1);
        let mut search = SearchState::new();
        search.set_query("ab", &grid);
        assert!(search.matches.is_empty());
        match change {
            "overwrite" => grid.goto(1, 0),
            "evict" => {
                grid.scroll_up(1);
                grid.goto(2, 0);
                assert_eq!(grid.scrollback_len(), 1);
                assert!(grid.scrollback_evicted() > 0);
            }
            "resize" => {
                grid.resize(16, 4);
                grid.goto(3, 0);
            }
            "alternate" => grid.enter_alt_screen(),
            _ => unreachable!(),
        }
        write_text(&mut grid, "abc");
        search.input_char('c', &grid);
        check_full_scan(&search, &grid, "abc");
        assert_eq!(search.matches.len(), 1, "{change}");
        assert!(!search.maybe_refresh_for_revision(&grid));
    }
}

/// Equal shape, revision and content counters do not establish grid identity. Check both a
/// direct replacement and the app's explicit pane rebind before editing the same prefix.
#[test]
fn same_stamp_different_grid_cannot_reuse_a_previous_rows_exclusion() {
    let old = grid_with_lines(8, 2, &["abc", "xyz"]);
    let other = grid_with_lines(8, 2, &["xyz", "abc"]);
    assert_ne!(old.identity(), other.identity());
    assert_eq!(old.revision(), other.revision());
    assert_eq!(old.content_seq(), other.content_seq());
    for rebind in [false, true] {
        let mut search = SearchState::new();
        search.bind_pane(1);
        search.set_query("ab", &old);
        if rebind {
            search.bind_pane(2);
        }
        search.input_char('c', &other);
        check_full_scan(&search, &other, "abc");
        assert_eq!(search.matches[0].row, 1);
    }
}

/// Scroll two edits across the history boundary while evicting one old row. The appended
/// rows also have fresh visible stamps, but each must be scanned only once.
#[test]
fn search_changed_rows_merge_history_visible_and_appended_rows_once() {
    let mut grid =
        grid_with_lines(12, 6, &["abc", "abc", "xyz", "abc", "xyz", "abc", "abc", "xyz"]);
    grid.set_scrollback_limit(4);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    let before = search.work();
    let seq = grid.content_seq();
    for (row, text) in [(0, "abc"), (2, "abc"), (3, "xyz"), (5, "abx")] {
        grid.goto(row, 0);
        write_text(&mut grid, text);
    }
    grid.scroll_up(3);
    grid.goto(3, 0);
    write_text(&mut grid, "abc abc");
    grid.goto(5, 0);
    write_text(&mut grid, "abc");
    // Changed absolute rows: 1 and 3 in history, 4 and 6 still visible, 7..=9 new.
    assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (4, 1));
    assert!(grid.scrollback_rows_changed_since(seq).eq([1, 3]));
    assert!(grid.visible_rows_changed_since(seq).eq([0, 2, 3, 4, 5]));
    assert!(search.maybe_refresh_for_revision(&grid));
    check_full_scan(&search, &grid, "ab");
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 7);
    assert_eq!(search.work().full_scans, before.full_scans);
    assert_eq!(search.work().matcher_builds, before.matcher_builds);
    assert_eq!(search.stamp_checks(), 10);
    assert_eq!(search.candidate_rows.as_slice(), &[0, 1, 2, 3, 5, 6, 7, 9]);

    // The double hit on row 7 contributes just one candidate; row 6 lacks the suffix.
    let refreshed = search.work();
    search.input_char('c', &grid);
    check_full_scan(&search, &grid, "abc");
    assert_eq!(search.work().rows_scanned - refreshed.rows_scanned, 8);
    assert_eq!(search.work().full_scans, refreshed.full_scans);
    assert_eq!(search.candidate_rows.as_slice(), &[0, 1, 2, 3, 5, 7, 9]);
}

/// Alternate changed rows gain and lose the prefix. Public hit edits and eviction must not
/// poison the surviving private candidates, including rows untouched by the revision.
#[test]
fn changed_row_merge_keeps_only_real_candidates_after_eviction() {
    let mut grid = grid_with_lines(12, 64, &["abc"; 68]);
    grid.set_scrollback_limit(4);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    for row in (0..64).step_by(2) {
        grid.goto(row, 0);
        write_text(&mut grid, "xyz");
    }
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.matches, find_in_grid(&grid, "ab", false));
    search.matches.clear();
    grid.scroll_up(1);
    for row in 0..64 {
        grid.goto(row, 0);
        write_text(&mut grid, if row % 2 == 0 { "xyz" } else { "abc" });
    }
    assert_eq!(grid.scrollback_evicted(), 1);
    assert!(search.maybe_refresh_for_revision(&grid));
    let before = search.work();
    search.input_char('c', &grid);
    check_full_scan(&search, &grid, "abc");
    // Three retained history hits and half of the visible rows contain the prefix.
    assert_eq!(search.matches.len(), 35);
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 35);
    assert_eq!(search.work().full_scans, before.full_scans);
}

/// A dense extension still counts as a whole-document pass when every row is possible.
#[test]
fn a_single_excluded_row_distinguishes_refinement_from_a_full_pass() {
    let mut grid = grid_with_lines(12, 2, &["needle"; 257]);
    grid.goto(1, 0);
    grid.erase_line();
    let mut search = SearchState::new();
    search.set_query("need", &grid);
    let before = search.work();
    search.input_str("l", &grid);
    check_full_scan(&search, &grid, "needl");
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 256);
    assert_eq!(search.work().full_scans, before.full_scans);
    write_text(&mut grid, "needle");
    assert!(search.maybe_refresh_for_revision(&grid));
    let prepared = search.work();
    search.input_char('e', &grid);
    check_full_scan(&search, &grid, "needle");
    assert_eq!(search.work().rows_scanned - prepared.rows_scanned, 257);
    assert_eq!(search.work().full_scans, prepared.full_scans + 1);
}

/// One nonmatching row makes the prefix eligible for narrowing. A rarer extension must not
/// pin the large match buffer for the rest of the search, even when one result survives.
#[test]
fn narrowing_a_dense_prefix_releases_excess_match_storage() {
    let mut lines = vec!["aaaaaaaaaaaaaaaa"; 1024];
    lines.extend(["ab", "none"]);
    let grid = grid_with_lines(24, 3, &lines);
    let mut search = SearchState::new();
    search.set_query("a", &grid);
    let old_capacity = search.matches.capacity();
    assert!(old_capacity >= 16 * 1024);
    search.input_char('b', &grid);
    check_full_scan(&search, &grid, "ab");
    assert_eq!(search.matches.len(), 1);
    assert!(search.matches.capacity() <= 2, "capacity={}", search.matches.capacity());
    assert!(search.candidate_rows.capacity() <= 2);
    search.input_char('z', &grid);
    assert_eq!((search.matches.capacity(), search.candidate_rows.capacity()), (0, 0));
}

/// An unchanged query can lose its dense history without a new query edit. Keep the three
/// visible hits at their rebased rows, not the storage for all the evicted matches.
#[test]
fn eviction_releases_both_search_buffers_without_an_edit() {
    let mut grid = grid_with_lines(12, 3, &["abc"; 512]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    assert_eq!((search.matches.len(), search.candidate_rows.len()), (512, 512));
    let before = search.work();
    grid.clear_scrollback();
    assert!(search.maybe_refresh_for_revision(&grid));
    assert_eq!(search.matches, find_in_grid(&grid, "ab", false));
    assert_eq!(search.candidate_rows.as_slice(), &[0, 1, 2]);
    assert_eq!(search.work().rows_scanned, before.rows_scanned);
    let retained = (search.matches.capacity(), search.candidate_rows.capacity());
    assert!(retained.0 <= 6 && retained.1 <= 6, "capacities={retained:?}");
}

/// `matches` is public presentation data. Even an in-place change preserving length and
/// sorted order cannot prove that an omitted row is impossible for a longer query.
#[test]
fn externally_edited_matches_cannot_hide_an_extension_hit() {
    let grid = grid_with_lines(12, 3, &["abc", "other", "abc"]);
    let mut search = SearchState::new();
    search.set_query("ab", &grid);
    search.matches[0].row = 1;
    search.input_char('c', &grid);
    check_full_scan(&search, &grid, "abc");
    assert_eq!(search.matches.len(), 2);
}
