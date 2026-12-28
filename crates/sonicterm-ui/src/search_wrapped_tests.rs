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

/// The whole logical lines of `grid`, matched as one text each by an independent engine. A match
/// that crosses a cut is not expected, so `None` means the line cannot be compared.
fn whole_line_matches(grid: &Grid, pattern: &str) -> Option<Vec<MatchRange>> {
    let regex = regex::Regex::new(pattern).unwrap();
    let total = grid.scrollback_len() + usize::from(grid.rows);
    let row_at = |row: usize| grid.row_at_abs(row as u64).unwrap();
    let mut out: Vec<MatchRange> = Vec::new();
    let mut start = 0;
    while start < total {
        let end = (start + 1..total)
            .find(|&row| !row_at(row).soft_wrapped_from_previous())
            .unwrap_or(total);
        let (mut text, mut owner) = (String::new(), Vec::new());
        for row in start..end {
            // The column a wide character on the next row left blank is no text of the line.
            let padded = row + 1 < end && row_at(row + 1).wrap_padded();
            let columns = row_at(row).len() - usize::from(padded);
            for (col, cell) in row_at(row).iter().take(columns).enumerate() {
                if !cell.flags.contains(CellFlags::WIDE_CONT) {
                    text.push(cell.ch);
                    text.push_str(cell.extras().unwrap_or_default());
                    let wide = cell.flags.contains(CellFlags::WIDE);
                    owner.resize(
                        text.len(),
                        (row as u32, col as u16, col as u16 + 1 + u16::from(wide)),
                    );
                }
            }
        }
        for hit in regex.find_iter(&text).filter(|hit| !hit.is_empty()) {
            let ((row, col_start, _), (end_row, _, col_end)) =
                (owner[hit.start()], owner[hit.end() - 1]);
            let evicted = grid.scrollback_evicted();
            if (evicted + u64::from(row)) / 64 != (evicted + u64::from(end_row)) / 64 {
                return None;
            }
            match out.last_mut() {
                Some(last) if (last.row, last.col_start) == (row, col_start) => {
                    (last.end_row, last.col_end) = (end_row, col_end);
                }
                _ => out.push(across(row, col_start, end_row, col_end)),
            }
        }
        start = end;
    }
    Some(out)
}

/// A cut is not an end of the line: `^`, `$` and word boundaries hold only where they hold in the
/// whole line, for a fresh scan, a refresh and a worker.
#[test]
fn a_cut_in_a_long_line_is_not_a_line_or_word_boundary() {
    let mut grid = Grid::new(4, 65);
    write_text(&mut grid, &"a".repeat(4 * 65));
    let find = |pattern: &str| find_regex_in_grid(&grid, pattern, true).unwrap();
    assert_eq!(find("^a"), [MatchRange::on_row(0, 0, 1)]);
    assert_eq!(find("a$"), [MatchRange::on_row(64, 3, 4)]);
    assert_eq!(find(r"\ba"), [MatchRange::on_row(0, 0, 1)]);
    assert_eq!(find(r"a\b"), [MatchRange::on_row(64, 3, 4)]);
    assert_eq!(find(r"\Ba\B").len(), 4 * 65 - 2);
}

/// Lines of any length give the matches of one pass over the whole line, unless a match crosses a cut.
#[test]
fn long_lines_match_like_their_whole_text() {
    let patterns = [
        "^a",
        "b$",
        "^ab",
        r"\bab",
        r"a\b",
        r"\Bb",
        r"b\B",
        "aab",
        r"\b[ab]\b",
        "^ |b $",
        "(?m)^b",
        "界$",
    ];
    let words = ["ab", "aab", "ba", "a界b", " b", "e\u{301}a", "b ", "a"];
    let mut compared = 0;
    for seed in 0..150 {
        let mut dice = Dice(seed * 104_729 + 3);
        let mut grid = Grid::new(2 + dice.roll(5) as u16, 3);
        grid.set_scrollback_limit([60, 170, 900][dice.roll(3) as usize]);
        for _ in 0..3 {
            (0..dice.roll(500)).for_each(|_| write_text(&mut grid, words[dice.roll(8) as usize]));
            grid.carriage_return();
            grid.linefeed();
        }
        for pattern in patterns {
            if let Some(expected) = whole_line_matches(&grid, pattern) {
                compared += 1;
                assert_eq!(
                    find_regex_in_grid(&grid, pattern, true).unwrap(),
                    expected,
                    "seed {seed} {pattern:?}"
                );
            }
        }
    }
    assert!(compared > 900, "only {compared} cases were comparable");
}

/// The character across a cut decides a boundary, so changing it rematches the unchanged part on
/// the other side: below the cut, above it, and above it when that part is history.
#[test]
fn a_change_across_a_cut_rematches_the_unchanged_part() {
    let check = |pattern: &str, mut grid: Grid, edit: &dyn Fn(&mut Grid)| {
        let mut direct = SearchState::new();
        let mut worker = SearchState::new();
        worker.defer_history(true);
        for field in [&mut direct, &mut worker] {
            field.mode = SearchMode::Regex;
            field.set_query(pattern, &grid);
        }
        finish_deferred(&mut worker, &mut grid, None);
        let before = direct.matches.clone();
        edit(&mut grid);
        direct.maybe_refresh_for_revision(&grid);
        finish_deferred(&mut worker, &mut grid, None);
        let expected = fresh(&grid, &direct);
        assert_ne!(expected, before, "{pattern} depends on the edited character");
        assert_eq!(direct.matches, expected, "{pattern}");
        assert_eq!(worker.matches, expected, "{pattern}");
    };
    let filled = |rows: u16, count: usize| {
        let mut grid = Grid::new(4, rows);
        grid.set_scrollback_limit(1000);
        write_text(&mut grid, &"a".repeat(4 * count));
        grid
    };
    // Row 63 is above the cut and row 64 below it. An edit of the last column also ends the wrap.
    check(r"a\b", filled(130, 130), &|grid| {
        grid.goto(64, 0);
        write_text(grid, " ");
    });
    check(r"\b\w+", filled(130, 130), &|grid| {
        let row = grid.row_mut(63);
        row[3].ch = ' ';
    });
    // The history part ends its line at the cut until later output continues it.
    check("a$", filled(2, 128), &|grid| write_text(grid, "aaaaa"));
}

/// A provisional viewport cannot decide the focus: the earlier match that a completed scan finds
/// is selected, however many provisional results were shown first.
#[test]
fn provisional_results_do_not_decide_the_final_focus() {
    let mut grid = grid_with_lines(6, 2, &["abcDEFghi", "EFg"]);
    let view = grid.freeze_view(Some(1));
    let mut seed = SearchState::new();
    seed.defer_history(true);
    seed.set_query("EFg", &grid);
    let mut scan = HistorySearch::new(&seed, &view);
    let provisional = scan.visible(&view, || false).unwrap();
    assert!(provisional.history_pending());
    while scan.has_work() {
        let (first, limit) = scan.next_range().unwrap();
        let loan = grid.freeze_search_rows(&view, first, limit).unwrap();
        assert!(scan.consume(&loan, || false));
    }
    let finished = scan.finish();
    assert_eq!(finished.matches, [across(0, 4, 1, 1), MatchRange::on_row(2, 0, 3)]);
    for shown in 0..3 {
        let mut field = seed.clone();
        (0..shown).for_each(|_| assert!(field.adopt_prepared(&provisional, 1)));
        assert!(field.adopt_prepared(&finished, 1));
        assert_eq!(field.current, Some(0), "after {shown} provisional results");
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
    let patterns = ["^a+", "b+a*$", r"\bab", "a+b?", "(aab)+", "界|b ", "^b", "a$", r"a\b", r"\Ba"];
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

/// The column a wide character leaves blank when it wraps is not searched, in either mode, by a fresh
/// scan or a worker, and a cut between two units of a long line knows the character before it.
#[test]
fn a_padding_column_is_not_part_of_the_searched_line() {
    let mut grid = Grid::new(5, 4);
    write_text(&mut grid, "abc/文件.txt");
    assert!(grid.row(1).wrap_padded());
    for (mode, query) in [(SearchMode::Substring, "c/文件"), (SearchMode::Regex, "c/文\\w")] {
        let mut search = SearchState::new();
        search.mode = mode;
        search.set_query(query, &grid);
        assert_eq!(search.matches, [across(0, 2, 1, 4)], "{query}");
        let mut field = SearchState::new();
        field.defer_history(true);
        field.mode = mode;
        field.set_query(query, &grid);
        finish_deferred(&mut field, &mut grid, None);
        assert_eq!(field.matches, search.matches, "{query}");
        search.set_query("/ ", &grid);
        assert!(search.matches.is_empty(), "the blank column has no text");
    }
    // Every row holds two letters and a blank, and the last one before a cut is a letter of the word.
    let mut long = Grid::new(3, 4);
    long.set_scrollback_limit(400);
    write_text(&mut long, &"文".repeat(300));
    let mut search = SearchState::new();
    search.mode = SearchMode::Regex;
    search.set_query(r"\b文", &long);
    assert_eq!(search.matches.len(), 1, "{:?}", search.matches);
    // Neither mode finds the blank column of a row at a cut, also when a longer query narrows a search.
    let last = long.scrollback_len() as u32 + u32::from(long.rows) - 1;
    for mode in [SearchMode::Substring, SearchMode::Regex] {
        let mut search = SearchState::new();
        search.mode = mode;
        search.set_query("文", &long);
        search.set_query("文 ", &long);
        // Only the last row ends in a blank that ends the line.
        assert_eq!(search.matches, [across(last, 0, last, 3)], "{mode:?}");
    }
}
