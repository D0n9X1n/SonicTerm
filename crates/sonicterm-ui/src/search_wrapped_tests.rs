//! A wrapped line is one text for every kind of scan, and every incremental path finds exactly
//! what a fresh scan finds.

use super::search_tests::{grid_with_lines, write_text};
use super::*;

fn across(row: u32, col_start: u16, end_row: u32, col_end: u16) -> MatchRange {
    MatchRange { row, col_start, end_row, col_end }
}

fn fresh(grid: &Grid, search: &SearchState) -> Vec<MatchRange> {
    match search.mode {
        SearchMode::Substring => find_in_grid(grid, &search.query, search.case_sensitive),
        SearchMode::Regex => {
            find_regex_in_grid(grid, &search.query, search.case_sensitive).unwrap()
        }
    }
}

/// Finish a deferred search the way a worker does, one loan at a time from a viewport at `top`.
fn finish_deferred(field: &mut SearchState, grid: &mut Grid, top: Option<u64>) {
    let view = grid.freeze_view(top);
    let start = view.view_top_abs();
    let mut scan = HistorySearch::new(field, &view);
    let visible = scan.visible(&view, || false).unwrap();
    let rows = visible.matches.iter().map(|hit| (hit.row, hit.col_start));
    assert!(rows.is_sorted(), "a provisional viewport keeps document order");
    assert!(!scan.has_work() || visible.history_pending());
    let mut turns = 4 * (grid.scrollback_len() + usize::from(grid.rows)) + 8;
    while scan.has_work() {
        turns = turns.checked_sub(1).expect("the scan makes progress");
        if scan.merge_retained() {
            continue;
        }
        let (first, limit) = scan.next_range().unwrap();
        let loan = grid.freeze_search_rows(&view, first, limit).unwrap();
        assert!(scan.consume(&loan, || false));
    }
    let finished = scan.finish();
    let cut = start != 0 && view.row_at_abs(start).is_some_and(Row::soft_wrapped_from_previous);
    if !cut && !view.continues_below() {
        let (first, last) = finished.visible_match_range(start, view.rows());
        assert_eq!(visible.matches, finished.matches[first..last], "no displayed line is cut");
    }
    assert!(field.adopt_prepared(&finished, start));
}

/// A name split by an automatic wrap is found once and counts once, in history and on screen.
#[test]
fn a_match_across_a_soft_wrap_is_found_and_counted_once() {
    let grid = grid_with_lines(6, 2, &["abcDEFghi", "", "abcDEFghi"]);
    assert_eq!(grid.scrollback_len(), 3, "the first copy is in history");
    let mut search = SearchState::new();
    search.set_query("EFg", &grid);
    assert_eq!(search.matches, [across(0, 4, 1, 1), across(3, 4, 4, 1)]);
    search.next();
    assert_eq!((search.count_label().as_str(), search.requested_scroll_row), ("1 of 2", Some(0)));
    search.next();
    assert_eq!((search.count_label().as_str(), search.requested_scroll_row), ("2 of 2", Some(3)));
    search.next();
    assert_eq!(search.current, Some(0));
    search.prev();
    assert_eq!(search.current, Some(1));
}

/// The same characters split by a real line break stay two lines, also when the first is full.
#[test]
fn a_real_line_break_never_joins_rows() {
    for lines in [["abcDEF", "ghi"], ["abcEF", "ghi"]] {
        let grid = grid_with_lines(6, 4, &lines);
        assert!(find_in_grid(&grid, "EFg", false).is_empty());
        assert!(find_regex_in_grid(&grid, r"EF\s*g", false).unwrap().is_empty());
    }
}

/// Wide characters keep their two cells on each side of a wrap.
#[test]
fn a_match_across_a_wrap_covers_whole_wide_characters() {
    let grid = grid_with_lines(6, 3, &["ab中文字符"]);
    assert_eq!(find_in_grid(&grid, "文字", false), [across(0, 4, 1, 2)]);
    let hit = across(0, 4, 1, 2);
    assert_eq!((hit.columns_on(0, 6), hit.columns_on(1, 6)), ((4, 6), (0, 2)));
}

/// Highlights are cut to the displayed rows and name the match they belong to.
#[test]
fn visible_spans_split_a_match_into_displayed_rows() {
    let grid = grid_with_lines(6, 2, &["xabcDEFghijklmn", "ab"]);
    let mut search = SearchState::new();
    search.mode = SearchMode::Regex;
    search.set_query("b.*l|ab", &grid);
    assert_eq!(search.matches, [across(0, 1, 0, 3), across(3, 0, 3, 2)]);
    search.set_query("c.*l|ab$|b ", &grid);
    let spans = |top, rows| search.visible_spans(top, rows, 6).collect::<Vec<_>>();
    assert_eq!(search.matches, [across(0, 3, 2, 1), across(3, 1, 3, 3)]);
    assert_eq!(spans(0, 4), [(0, 0, (3, 6)), (0, 1, (0, 6)), (0, 2, (0, 1)), (1, 3, (1, 3))]);
    assert_eq!(spans(1, 1), [(0, 1, (0, 6))]);
    assert_eq!(spans(2, 2), [(0, 2, (0, 1)), (1, 3, (1, 3))]);
}

/// Regular expressions read the whole line: greedy matches cross the wrap, and anchors and word
/// boundaries see the text on both sides of it.
#[test]
fn regex_reads_a_wrapped_line_as_one_text() {
    let grid = grid_with_lines(6, 4, &["go /usr/lib/x", "end"]);
    let find = |pattern: &str| find_regex_in_grid(&grid, pattern, true).unwrap();
    assert_eq!(find(r"/[\w/]+"), [across(0, 3, 2, 1)]);
    assert_eq!(find(r"^\w+"), [MatchRange::on_row(0, 0, 2), MatchRange::on_row(3, 0, 3)]);
    assert_eq!(find(r"\busr\b"), [across(0, 4, 1, 1)]);
    assert!(find(r"\br/").is_empty(), "the wrap is not a word boundary");
    assert_eq!(find(r"x\s*$"), [across(2, 0, 2, 6)]);
}

/// A match that starts above the viewport still belongs to it, and focus treats it as nearby.
#[test]
fn a_match_reaching_into_the_viewport_is_visible_and_nearest() {
    let grid = grid_with_lines(6, 2, &["abcDEFghi", "x", "abcDEF"]);
    let mut search = SearchState::new();
    search.set_query("EFghi", &grid);
    assert_eq!(search.matches, [across(0, 4, 1, 3)]);
    assert_eq!(search.visible_match_range(1, 2), (0, 1));
    assert_eq!(search.visible_match_range(2, 2), (1, 1));
    search.anchor_to_viewport(1);
    assert_eq!(search.current, Some(0));
    let mut two = SearchState::new();
    two.matches = vec![across(0, 4, 2, 3), MatchRange::on_row(2, 5, 6)];
    two.select_nearest(1, 0);
    assert_eq!(two.current, Some(0), "a middle row lies inside the match");
    two.select_nearest(2, 5);
    assert_eq!(two.current, Some(1));
    let hash = two.presentation_hash(1, 2);
    two.matches[0].end_row = 1;
    assert_ne!(two.presentation_hash(1, 2), hash, "the last row is part of what is painted");
}

/// Output that continues a line which already scrolled into history joins the text there. Only
/// that line is read again, by a refresh and by a worker.
#[test]
fn output_continuing_a_history_line_rescans_only_that_line() {
    let mut grid = Grid::new(6, 2);
    grid.set_scrollback_limit(500);
    for _ in 0..200 {
        write_text(&mut grid, "row");
        grid.carriage_return();
        grid.linefeed();
    }
    write_text(&mut grid, "abcDEF");
    let mut direct = SearchState::new();
    direct.set_query("EFg", &grid);
    let mut worker = SearchState::new();
    worker.defer_history(true);
    worker.set_query("EFg", &grid);
    finish_deferred(&mut worker, &mut grid, None);
    let scanned = (direct.work().rows_scanned, worker.work().rows_scanned);
    write_text(&mut grid, "ghi");
    grid.carriage_return();
    grid.linefeed();
    let line = grid.scrollback_len() as u32 - 1;
    assert!(direct.maybe_refresh_for_revision(&grid));
    finish_deferred(&mut worker, &mut grid, None);
    assert_eq!(direct.matches, [across(line, 4, line + 1, 1)]);
    assert_eq!(worker.matches, direct.matches);
    assert!(direct.work().rows_scanned - scanned.0 <= 4);
    assert!(worker.work().rows_scanned - scanned.1 <= 6);
}

/// Evicting the first rows of a wrapped line changes what its remaining rows can match.
#[test]
fn eviction_inside_a_line_rescans_its_remaining_rows() {
    let mut grid = grid_with_lines(4, 2, &["aabaabaabaabaab", "", ""]);
    let mut worker = SearchState::new();
    worker.defer_history(true);
    let mut direct = SearchState::new();
    for field in [&mut worker, &mut direct] {
        field.mode = SearchMode::Regex;
        field.set_query("^aab|baa", &grid);
    }
    finish_deferred(&mut worker, &mut grid, None);
    grid.set_scrollback_limit(grid.scrollback_len() - 1);
    assert!(grid.row_at_abs(0).unwrap().soft_wrapped_from_previous());
    direct.maybe_refresh_for_revision(&grid);
    finish_deferred(&mut worker, &mut grid, None);
    let expected = fresh(&grid, &direct);
    assert!(!expected.is_empty());
    assert_eq!(direct.matches, expected);
    assert_eq!(worker.matches, expected);
}

/// Joining a long line to the one above, or splitting it, moves the bounded parts below the edit.
/// Rows there did not change, but a match can now fall across or inside a different part.
#[test]
fn moving_the_start_of_a_long_line_rescans_the_parts_that_moved() {
    for first in [20_u16, 45, 70] {
        let mut grid = Grid::new(4, 200);
        let fill = |grid: &mut Grid, row: u16, count: usize| {
            grid.goto(row, 0);
            (0..count).for_each(|_| write_text(grid, "aab"));
        };
        fill(&mut grid, 0, usize::from(first) * 4 / 3);
        fill(&mut grid, first, 230);
        let mut direct = SearchState::new();
        let mut worker = SearchState::new();
        worker.defer_history(true);
        for field in [&mut direct, &mut worker] {
            field.mode = SearchMode::Regex;
            field.set_query("(aab)+", &grid);
        }
        finish_deferred(&mut worker, &mut grid, None);
        for join in [true, false] {
            grid.goto(first - 1, 3);
            write_text(&mut grid, if join { "aa" } else { "a" });
            assert_eq!(grid.row(first).soft_wrapped_from_previous(), join);
            direct.maybe_refresh_for_revision(&grid);
            finish_deferred(&mut worker, &mut grid, None);
            let expected = fresh(&grid, &direct);
            assert_eq!(direct.matches, expected, "line start {first}, joined {join}");
            assert_eq!(worker.matches, expected, "line start {first}, joined {join}");
        }
    }
}

/// A small deterministic generator, so a failure names the seed that repeats it.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963);
        (self.0 >> 33) % sides
    }
}

/// Apply one random edit that can make, break, move or evict wrapped rows.
fn disturb(grid: &mut Grid, dice: &mut Dice) {
    let row = dice.roll(u64::from(grid.rows)) as u16;
    let other = dice.roll(u64::from(grid.rows)) as u16;
    let (top, bottom) = (row.min(other), row.max(other));
    match dice.roll(24) {
        0..=9 => {
            let words = ["ab", "aab", "ba", "a界b", " b", "e\u{301}a", "abaabaaabbaab"];
            (0..=dice.roll(4)).for_each(|_| write_text(grid, words[dice.roll(7) as usize]));
        }
        10..=13 => {
            grid.carriage_return();
            grid.linefeed();
        }
        14 => grid.goto(row, dice.roll(u64::from(grid.cols)) as u16),
        15 => grid.erase_line_to_end(),
        16 => grid.erase_cells(row, dice.roll(u64::from(grid.cols)) as u16, 2),
        17 => grid.scroll_region_up(top, bottom, 1),
        18 => grid.scroll_region_down(top, bottom, 1),
        19 => grid.scroll_up(1),
        20 => match dice.roll(4) {
            0 => grid.erase_below(),
            1 => grid.erase_above(),
            2 => grid.erase_screen(),
            _ => grid.row_mut(row)[0].ch = 'a',
        },
        21 => (0..dice.roll(150)).for_each(|_| write_text(grid, "aba")),
        22 => grid.set_scrollback_limit(dice.roll(260) as usize),
        _ => match dice.roll(6) {
            0 if grid.is_alt() => grid.leave_alt_screen(),
            0 => grid.enter_alt_screen(),
            1 => grid.resize(3 + dice.roll(6) as u16, 2 + dice.roll(5) as u16),
            _ => {}
        },
    }
}

/// Refreshes, extensions, small completions and worker scans of any viewport agree with a fresh
/// scan after every random edit, for literals and for patterns that look past a match.
#[test]
fn random_edits_keep_every_incremental_scan_equal_to_a_fresh_scan() {
    let queries = ["a", "aa", "aab", "ba", "b", "界b", "aba", "é"];
    let patterns = ["^a+", "b+a*$", r"\bab", "a+b?", "(aab)+", "界|b "];
    for seed in 0..400 {
        let mut dice = Dice(seed * 7919 + 1);
        let mut grid = Grid::new(3 + dice.roll(6) as u16, 2 + dice.roll(5) as u16);
        grid.set_scrollback_limit([12, 90, 240][dice.roll(3) as usize]);
        let regex = seed % 2 == 1;
        let mut fields = [SearchState::new(), SearchState::new(), SearchState::new()];
        for (index, field) in fields.iter_mut().enumerate() {
            field.bind_pane(7);
            field.defer_history(index != 0);
            if regex {
                field.mode = SearchMode::Regex;
            }
        }
        for step in 0..40 {
            (0..dice.roll(4)).for_each(|_| disturb(&mut grid, &mut dice));
            let edit = dice.roll(4);
            let choice = dice.roll(if regex { patterns.len() } else { queries.len() } as u64);
            let letter = ['a', 'b'][dice.roll(2) as usize];
            let top = dice.roll(grid.scrollback_len() as u64 + 2);
            let top = (dice.roll(3) != 0).then_some(top);
            for (index, field) in fields.iter_mut().enumerate() {
                match edit {
                    _ if step == 0 => field.set_query(queries[0], &grid),
                    0 if regex => field.set_query(patterns[choice as usize], &grid),
                    0 => field.set_query(queries[choice as usize], &grid),
                    1 if !regex => field.input_char(letter, &grid),
                    _ => {}
                }
                match index {
                    0 => drop(field.maybe_refresh_for_revision(&grid)),
                    1 => finish_deferred(field, &mut grid, top),
                    _ => match grid.freeze_small_search(top.unwrap_or(u64::MAX)) {
                        Some(small) => field.complete_small(&small),
                        None => finish_deferred(field, &mut grid, None),
                    },
                }
                let expected = fresh(&grid, field);
                assert_eq!(
                    field.matches, expected,
                    "seed {seed} step {step} path {index} {:?}",
                    field.query
                );
            }
        }
    }
}
