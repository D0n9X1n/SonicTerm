use super::*;
use crate::grid::grid_test_support::*;
use crate::line::Cluster;
use sonicterm_types::FatAttributes;
use std::mem::size_of;

#[test]
fn scrollback_limit_zero_recycles_rows_without_history() {
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(0);
    for character in "abcd".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.linefeed();
    for character in "efgh".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.linefeed();

    assert_eq!(grid.scrollback_len(), 0);
    assert_eq!(text(&grid, 0), "efgh");
    assert_eq!(text(&grid, 1), "    ");
}

#[test]
fn region_scroll_does_not_touch_scrollback_for_partial_region() {
    let mut grid = Grid::new(4, 4);
    for (row, label) in ["1111", "2222", "3333", "4444"].into_iter().enumerate() {
        grid.goto(row as u16, 0);
        for character in label.chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }

    grid.scroll_region_up(1, 2, 1);

    assert_eq!(grid.scrollback_len(), 0);
    assert_eq!(text(&grid, 0), "1111");
    assert_eq!(text(&grid, 1), "3333");
    assert_eq!(text(&grid, 2), "    ");
    assert_eq!(text(&grid, 3), "4444");
}

#[test]
fn full_region_scroll_routes_to_scrollback() {
    let mut grid = Grid::new(4, 2);
    for character in "abcd".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.goto(1, 0);
    for character in "efgh".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }

    grid.scroll_region_up(0, 1, 1);

    assert_eq!(grid.scrollback_len(), 1);
    assert_eq!(grid.scrollback_row(0).unwrap()[0].ch, 'a');
    assert_eq!(text(&grid, 0), "efgh");
}

/// Fixed-position and partial-region scrolling clear every uncertain wrap boundary.
#[test]
fn structural_scrolls_clear_uncertain_wrap_provenance() {
    let mut down = Grid::new(4, 4);
    down.set_soft_wrapped_from_previous(1, true);
    down.set_soft_wrapped_from_previous(2, true);
    down.scroll_down(1);
    assert!(down.rows_iter().all(|row| !row.soft_wrapped_from_previous()));

    let mut region = Grid::new(4, 5);
    for row in 1..5 {
        region.set_soft_wrapped_from_previous(row, true);
    }
    region.scroll_region_up(1, 3, 1);
    assert!(!region.row(1).soft_wrapped_from_previous());
    assert!(!region.row(2).soft_wrapped_from_previous());
    assert!(!region.row(3).soft_wrapped_from_previous());
    assert!(!region.row(4).soft_wrapped_from_previous());
}

/// Recycled blank rows drop stale provenance while an evicted predecessor remains detectable.
#[test]
fn scroll_recycling_resets_blanks_and_preserves_missing_predecessor_evidence() {
    let mut grid = Grid::new(2, 2);
    grid.set_scrollback_limit(1);
    grid.set_soft_wrapped_from_previous(1, true);

    grid.scroll_up(1);
    assert!(!grid.row(1).soft_wrapped_from_previous());

    grid.set_soft_wrapped_from_previous(1, true);
    grid.scroll_up(1);

    assert_eq!(grid.scrollback_evicted(), 1);
    assert!(grid.scrollback_row(0).unwrap().soft_wrapped_from_previous());
    assert!(!grid.row(1).soft_wrapped_from_previous());
}

#[test]
fn custom_fill_is_used_for_scroll_rows() {
    let mut grid = Grid::new(3, 1);
    let fill = Cell::plain('.', Color::Indexed(1), Color::Indexed(2), CellFlags::empty());

    grid.scroll_up_with(1, fill.clone());

    assert_eq!(text(&grid, 0), "...");
    assert_eq!(grid.row(0)[0].fg, fill.fg);
    assert_eq!(grid.row(0)[0].bg, fill.bg);
}

/// Nonempty marks give each rich fill a distinct allocation to track through a scroll.
fn rich_scroll_fill() -> Cell {
    let mut fill = Cell::plain('e', Color::Indexed(1), Color::Indexed(2), CellFlags::BOLD);
    fill.set_hyperlink(Some(HyperlinkId((1 << 40) + 7)));
    fill.set_extras(Some("\u{0301}\u{0300}".into()));
    fill
}

/// Exercise recycled, compacted and pinned rows. The seed never matches the fill, so at
/// least one column needs a new value regardless of which row receives the owned cell.
fn check_scroll_fill_transfer(top: u16, bottom: u16, up: bool, scroll: fn(&mut Grid, u16, Cell)) {
    for (limit, pinned) in [(0, false), (0, true), (1, false), (4, false), (4, true)] {
        for requested in [0, 1, 2, u16::MAX] {
            let mut grid = Grid::new(4, 5);
            grid.set_scrollback_limit(limit);
            for row in 0..grid.rows {
                let label = plain(char::from(b'a' + row as u8));
                grid.row_mut(row).fill_range(0, 4, label);
                // A nonuniform short eject keeps its buffer in history until the next eviction.
                if limit == 1 {
                    grid.row_mut(row)[3] = plain('!');
                }
            }
            grid.clear_dirty();
            let before: Vec<_> = grid.rows_iter().cloned().collect();
            let view = pinned.then(|| grid.freeze_view(None));
            let seq = grid.content_seq();
            let revision = grid.revision();
            let fill = rich_scroll_fill();
            let expected = fill.clone();
            let original = fill.extras().unwrap().as_ptr();
            scroll(&mut grid, requested, fill);

            let count = requested.min(bottom - top + 1);
            let ejected = if up && top == 0 && bottom == grid.rows - 1 { count } else { 0 };
            let kept = usize::from(ejected).min(limit);
            assert_eq!(grid.lines_scrolled(), u64::from(ejected));
            assert_eq!(grid.scrollback_len(), kept);
            assert!(grid
                .scrollback_iter()
                .eq(&before[usize::from(ejected) - kept..usize::from(ejected)]));
            assert_eq!(grid.revision() != revision, count != 0);
            assert_eq!(grid.content_seq() != seq, count != 0);
            let mut payloads = HashSet::new();
            let mut clone_location = None;
            for row in 0..grid.rows {
                let shifted = (top..=bottom).contains(&row) && count != 0;
                assert_eq!(grid.is_row_dirty(row), shifted);
                let source = if !shifted {
                    Some(row)
                } else if up {
                    (row + count <= bottom).then_some(row + count)
                } else {
                    row.checked_sub(count).filter(|source| *source >= top)
                };
                let line = grid.row(row);
                if let Some(source) = source {
                    assert_eq!(line, &before[usize::from(source)]);
                    continue;
                }
                assert!(!line.soft_wrapped_from_previous());
                assert_eq!(
                    grid.row_content_seq_at_abs(kept as u64 + u64::from(row)),
                    Some(grid.content_seq())
                );
                for (column, cell) in line.iter().enumerate() {
                    assert_eq!(cell, &expected);
                    let payload = cell.extras().unwrap().as_ptr();
                    assert!(payloads.insert(payload), "each exposed cell owns its marks");
                    if payload != original {
                        clone_location = Some((row, column));
                    }
                }
            }
            assert_eq!(payloads.len(), usize::from(count) * 4);
            assert_eq!(
                payloads.contains(&original),
                count != 0,
                "limit={limit} pinned={pinned} requested={requested}"
            );
            if let Some((row, column)) = clone_location {
                let cell = &mut grid.row_mut(row)[column];
                cell.set_hyperlink(None);
                cell.set_extras(None);
                assert_eq!(
                    grid.rows_iter().flat_map(Line::iter).filter(|cell| **cell == expected).count(),
                    payloads.len() - 1
                );
            }
            if let Some(view) = view {
                for (index, saved) in before.iter().enumerate() {
                    assert_eq!(view.row_at_abs(index as u64), Some(saved));
                    assert_eq!(
                        view.row_content_seq_at_abs(index as u64),
                        Some(saved.content_seq())
                    );
                }
            }
        }
    }
}

/// Upward rotation transfers one payload across all exposed rows, including history ejects.
#[test]
fn scroll_fill_transfer_up() {
    check_scroll_fill_transfer(0, 4, true, Grid::scroll_up_with);
}

/// Full-height margins must forward the owned fill and preserve upward history routing.
#[test]
fn scroll_fill_transfer_full_region_up() {
    check_scroll_fill_transfer(0, 4, true, |grid, count, fill| {
        grid.scroll_region_up_with(0, 4, count, fill)
    });
}

/// Downward rotation reuses the fill without sending the discarded bottom rows to history.
#[test]
fn scroll_fill_transfer_down() {
    check_scroll_fill_transfer(0, 4, false, Grid::scroll_down_with);
}

/// A partial upward scroll transfers the fill inside the margins only.
#[test]
fn scroll_fill_transfer_region_up() {
    check_scroll_fill_transfer(1, 3, true, |grid, count, fill| {
        grid.scroll_region_up_with(1, 3, count, fill)
    });
}

/// A partial downward scroll transfers the fill inside the margins only.
#[test]
fn scroll_fill_transfer_region_down() {
    check_scroll_fill_transfer(1, 3, false, |grid, count, fill| {
        grid.scroll_region_down_with(1, 3, count, fill)
    });
}

/// Writing past the margin wraps a real wide pair. It moves intact into history or
/// recycles into a clean fill row, without changing the pair or wrap in a held view.
#[test]
fn scroll_fill_transfer_wide_wrap_geometry() {
    for limit in [0, 2] {
        for pinned in [false, true] {
            let mut grid = Grid::new(4, 2);
            grid.set_scrollback_limit(limit);
            for character in "abcd界".chars() {
                grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
            }
            let wide = grid.row(1).clone();
            assert!(wide.soft_wrapped_from_previous());
            assert!(wide[0].flags.contains(CellFlags::WIDE));
            assert!(wide[1].flags.contains(CellFlags::WIDE_CONT));
            let view = pinned.then(|| grid.freeze_view(None));
            let fill = rich_scroll_fill();
            grid.scroll_up_with(1, fill.clone());
            assert_eq!(grid.row(0), &wide);
            grid.scroll_up_with(1, fill.clone());
            assert_eq!(grid.scrollback_len(), limit);
            if limit != 0 {
                assert_eq!(grid.scrollback_row(1), Some(&wide));
            }
            for row in grid.rows_iter() {
                assert!(!row.soft_wrapped_from_previous());
                assert_eq!(row.len(), 4);
                assert!(row.iter().all(|cell| *cell == fill));
            }
            if let Some(view) = view {
                assert_eq!(view.row_at_abs(1), Some(&wide));
                assert_eq!(view.row_content_seq_at_abs(1), Some(wide.content_seq()));
            }
        }
    }
}

/// A wide pair alone cannot pay for runs. Trimming keeps one suffix cell in history,
/// leaving 77 matching payloads in the released buffer and three columns to fill.
#[test]
fn scroll_fill_transfer_matching_trim() {
    let mut grid = Grid::new(80, 1);
    grid.put_char('界', Color::Default, Color::Default, CellFlags::empty());
    let fill = rich_scroll_fill();
    grid.row_mut(0).fill_range(2, 80, fill.clone());
    let seed = grid.row(0).clone();
    assert!(seed[0].flags.contains(CellFlags::WIDE));
    assert!(seed[1].flags.contains(CellFlags::WIDE_CONT));
    let buffer = std::ptr::from_ref(&grid.row(0)[0]);
    let marks = |cell: &Cell| cell.extras().unwrap().as_ptr();
    let suffix: HashSet<_> = grid.row(0).iter().skip(2).map(marks).collect();
    assert_eq!(suffix.len(), 78);
    let original = marks(&fill);
    grid.scroll_up_with(1, fill);

    let stored = grid.scrollback_row(0).unwrap();
    assert!(stored.is_trimmed());
    assert_eq!(stored, &seed);
    let blank = grid.row(0);
    assert!(blank.storage().is_flat());
    assert_eq!(std::ptr::from_ref(&blank[0]), buffer);
    assert!(blank.iter().all(|cell| *cell == seed[2]));
    let payloads: HashSet<_> = blank.iter().map(marks).collect();
    assert_eq!(payloads.len(), 80);
    assert_eq!(payloads.intersection(&suffix).count(), 77);
    assert!(payloads.contains(&original), "new columns must retain the incoming marks");
}

/// A plain cell holding `character`.
fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// Write `text_len` cycling letters, offset by `seed`, from column 0 of the cursor row, then CR LF.
fn print_short_line(grid: &mut Grid, seed: usize, text_len: usize) {
    for column in 0..text_len {
        let letter = char::from(b'a' + ((seed + column) % 26) as u8);
        grid.put_char(letter, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.carriage_return();
    grid.linefeed();
}

/// The text of a row, every column.
fn row_text(row: &Line) -> String {
    row.iter().map(|cell| cell.ch).collect()
}

/// Rewrite the bottom visible row as one of three eject shapes: 0 uniform (compresses), 1 thirty
/// letters then blanks (trims), 2 a letter in every column (stays flat).
fn write_bottom_row_kind(grid: &mut Grid, kind: usize) {
    let cols = usize::from(grid.cols);
    let bottom = grid.rows - 1;
    let row = grid.row_mut(bottom);
    match kind {
        0 => row.fill_range(0, cols, plain('=')),
        1 => {
            for column in 0..30 {
                assert!(row.set(column, plain(char::from(b'a' + (column % 26) as u8))));
            }
            row.fill_range(30, cols, Cell::default());
        }
        _ => {
            for column in 0..cols {
                assert!(row.set(column, plain(char::from(b'a' + (column % 26) as u8))));
            }
        }
    }
}

/// Equal glyphs can differ in just a high link bit or one combining mark. A one-cell run
/// between longer spans must keep both boundaries, the incoming wrap and its original stamp.
#[test]
fn cold_history_eject_preserves_rich_runs_and_borrowed_metadata() {
    let mut grid = Grid::new(80, 1);
    let first = HyperlinkId(7);
    let second = HyperlinkId((1 << 40) + 7);
    for _ in 0..80 {
        grid.put_char('-', Color::Default, Color::Default, CellFlags::empty());
    }
    for column in 0..40 {
        let link = if column < 23 { first } else { second };
        let mark = if column < 24 { '\u{0301}' } else { '\u{0300}' };
        grid.put_char_linked('x', Color::Default, Color::Default, CellFlags::BOLD, Some(link));
        grid.put_char(mark, Color::Default, Color::Default, CellFlags::empty());
    }
    let original = grid.row(0).clone();
    assert!(original.storage().is_flat() && original.soft_wrapped_from_previous());
    let stamp = grid.row_content_seq_at_abs(1).unwrap();
    // Public trimming still returns the reusable fill copies, even for a profitable run row.
    let mut trimmed = original.clone();
    let released = trimmed.try_trim().unwrap();
    assert!(trimmed.is_trimmed() && released.len() == 39);
    assert!(released.iter().all(|cell| *cell == Cell::default()));
    let trimmed_bytes = trimmed.approx_capacity_byte_size() + trimmed.fat_attribute_bytes();
    let before = grid.retained_amount_by_region().history.bytes;
    grid.scroll_up(1);
    let row = grid.scrollback_row(1).unwrap();
    assert_eq!(row, &original);
    assert_eq!(grid.row_content_seq_at_abs(1), Some(stamp));
    assert!(row.get_range(22, 42).rev().eq(original.get_range(22, 42).rev()));
    assert_eq!(row[23].hyperlink(), Some(second));
    assert_eq!(row[24].extras(), Some("\u{0300}"));
    let mut live = HashSet::new();
    grid.collect_live_hyperlinks(&mut live);
    assert_eq!(live, HashSet::from([first, second]));
    let charged = grid.retained_amount_by_region().history.bytes - before;
    assert!(charged + 256 <= trimmed_bytes && charged * 4 <= trimmed_bytes * 3);
    let crate::line::LineStorage::Cluster(runs) = row.storage() else { panic!("four runs") };
    assert_eq!(runs.iter().map(|run| run.count).collect::<Vec<_>>(), [23, 1, 16, 40]);
    let view = grid.freeze_view(Some(1));
    assert!(std::ptr::eq(view.row_at_abs(1).unwrap(), grid.row_at_abs(1).unwrap()));
    grid.resize(23, 1);
    grid.resize(80, 1);
    assert!(grid.scrollback_row(1).unwrap().get_range(23, 80).all(|cell| *cell == Cell::default()));
    grid.clear_scrollback();
    assert_eq!(view.row_at_abs(1), Some(&original));
    assert_eq!(view.row_content_seq_at_abs(1), Some(stamp));
}

/// Only an eligible trim may become runs. The fill counts toward four, and the savings
/// baseline is the prefix plus one fill, not the full width. A pinned row stays shared.
#[test]
fn cold_history_eject_respects_trim_savings_run_limit_and_pins() {
    let run_bytes = 4 * size_of::<Cluster>();
    let cutoff = (run_bytes + 256).div_ceil(size_of::<Cell>()) - 1;
    assert!(cutoff > 3 && cutoff < 59);
    assert!(cutoff * size_of::<Cell>() < run_bytes + 256);
    assert!((cutoff + 1) * size_of::<Cell>() >= run_bytes + 256);
    for (prefix, pinned) in
        [(60, false), (cutoff - 1, false), (cutoff, true), (cutoff, false), (59, false)]
    {
        let mut grid = Grid::new(80, 1);
        let row = grid.row_mut(0);
        row.fill_range(0, prefix - 2, plain('a'));
        row[prefix - 2] = plain('b');
        row[prefix - 1] = plain('c');
        let original = row.clone();
        let held = pinned.then(|| grid.freeze_view(None));
        grid.scroll_up(1);
        let stored = grid.scrollback_row(0).unwrap();
        assert_eq!(stored, &original);
        if let Some(view) = held {
            assert!(std::ptr::eq(stored, view.row_at_abs(0).unwrap()));
            assert!(stored.storage().is_flat());
        } else if prefix == 60 {
            assert!(stored.storage().is_flat(), "the fill saves less than a quarter");
        } else if prefix < cutoff {
            assert!(stored.is_trimmed(), "runs save less than 256 bytes over trimming");
        } else {
            assert!(stored.is_clustered(), "prefix {prefix} meets both savings floors");
        }
    }
}

/// A short linked run can meet the byte floor only by eliminating duplicate boxes and marks.
/// Count the representative once and keep the smaller saving in trimmed form.
#[test]
fn cold_history_eject_counts_only_redundant_rare_payloads() {
    // The duplicate payloads must also pay the overhead of two run counts. Choose a
    // repeat count leaving room for at least one mark on both sides of the byte floor.
    let duplicate_bytes = 256 + 2 * (size_of::<Cluster>() - size_of::<Cell>());
    let fixed = size_of::<Cell>() + size_of::<FatAttributes>();
    let mark = "\u{0301}";
    let duplicates = if duplicate_bytes / 4 >= fixed + 2 * mark.len() { 4 } else { 2 };
    let cutoff = duplicate_bytes / duplicates - fixed;
    assert!(cutoff > mark.len());
    for extra_bytes in [cutoff - mark.len(), cutoff] {
        let mut grid = Grid::new(80, 1);
        let mut linked = plain('x');
        linked.set_hyperlink(Some(HyperlinkId(7)));
        let marks = mark.repeat(extra_bytes / mark.len());
        assert_eq!(marks.len(), extra_bytes);
        linked.set_extras(Some(marks.into_boxed_str()));
        grid.row_mut(0).fill_range(0, duplicates + 1, linked);
        let mut trimmed = grid.row(0).clone();
        assert!(trimmed.try_trim().is_some());
        let before = trimmed.approx_capacity_byte_size() + trimmed.fat_attribute_bytes();
        grid.scroll_up(1);
        let stored = grid.scrollback_row(0).unwrap();
        assert_eq!(stored, &trimmed);
        let after = grid.retained_amount_by_region().history.bytes;
        let run_bytes = 2 * size_of::<Cluster>() + size_of::<FatAttributes>() + extra_bytes;
        assert!(run_bytes * 4 <= before * 3);
        if extra_bytes < cutoff {
            assert!(before - run_bytes < 256);
            assert!(stored.is_trimmed());
            assert_eq!(after, before);
        } else {
            assert_eq!(before - run_bytes, 256);
            assert!(stored.is_clustered());
            assert_eq!(before - after, 256);
        }
    }
}

/// The singleton survives both encodings. Its payload changes the denominator but not the
/// saving. Direct cell assignment allows larger extras than the terminal writer accepts.
#[test]
fn cold_history_eject_requires_a_quarter_of_the_whole_trimmed_row() {
    let mark = "\u{0301}";
    let repeated = size_of::<FatAttributes>() + mark.len();
    let trimmed = 11 * size_of::<Cell>() + 9 * repeated + size_of::<FatAttributes>();
    let runs = 3 * size_of::<Cluster>() + repeated + size_of::<FatAttributes>();
    let saving = trimmed - runs;
    assert!(saving >= 256 && saving * 4 > trimmed);
    let cutoff = saving * 4 - trimmed;
    for extra_bytes in [cutoff + mark.len(), cutoff] {
        let mut grid = Grid::new(80, 1);
        let mut linked = plain('x');
        linked.set_hyperlink(Some(HyperlinkId(7)));
        linked.set_extras(Some(mark.into()));
        let row = grid.row_mut(0);
        row.fill_range(0, 9, linked);
        let extras = mark.repeat(extra_bytes / mark.len());
        assert_eq!(extras.len(), extra_bytes);
        row[9].set_extras(Some(extras.into_boxed_str()));
        let mut reference = row.clone();
        assert!(reference.try_trim().is_some());
        let before = reference.approx_capacity_byte_size() + reference.fat_attribute_bytes();
        assert_eq!(before, trimmed + extra_bytes);
        grid.scroll_up(1);
        let stored = grid.scrollback_row(0).unwrap();
        assert_eq!(stored, &reference);
        let after = grid.retained_amount_by_region().history.bytes;
        if extra_bytes > cutoff {
            assert!(saving * 4 < before && stored.is_trimmed());
            assert_eq!(after, before);
        } else {
            assert_eq!(saving * 4, before);
            assert!(stored.is_clustered());
            assert_eq!(after, runs + extra_bytes);
        }
    }
}

/// Even a profitable linked prefix cannot bypass the trim's byte floor or wide-fill veto.
/// One extra blank makes the otherwise identical narrow row eligible on its own.
#[test]
fn cold_history_eject_requires_a_safe_profitable_fill() {
    let mut linked = plain('x');
    linked.set_hyperlink(Some(HyperlinkId(7)));
    linked.set_extras(Some("\u{0301}".into()));
    for (cols, flags, eligible) in [
        (20, CellFlags::empty(), false),
        (80, CellFlags::WIDE, false),
        (80, CellFlags::WIDE_CONT, false),
        (80, CellFlags::empty(), true),
        (21, CellFlags::empty(), true),
    ] {
        let mut grid = Grid::new(cols, 1);
        let row = grid.row_mut(0);
        row.fill_range(0, 9, linked.clone());
        row.fill_range(
            9,
            usize::from(cols),
            Cell::plain(' ', Color::Default, Color::Default, flags),
        );
        let original = row.clone();
        let mut reference = original.clone();
        let saving = (usize::from(cols) - 10) * size_of::<Cell>();
        assert_eq!(saving >= 256, cols != 20);
        assert_eq!(reference.try_trim().is_some(), eligible);
        grid.scroll_up(1);
        let stored = grid.scrollback_row(0).unwrap();
        assert_eq!(stored, &original);
        if eligible {
            assert!(stored.is_clustered());
        } else {
            assert!(stored.storage().is_flat());
        }
    }
}

/// A two-column glyph beside a repeated prefix must read and clip like the flat row.
/// Ordinary text and a fifth run remain trimmed even when the prefix has long repeats.
#[test]
fn cold_history_eject_keeps_text_and_wide_boundaries() {
    for text in ["ordinary text", "bcd", "界"] {
        let mut grid = Grid::new(80, 1);
        grid.row_mut(0).fill_range(0, 32, plain('a'));
        grid.goto(0, 32);
        for character in text.chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
        let mut expected = grid.row(0).clone();
        grid.scroll_up(1);
        let row = grid.scrollback_row(0).unwrap();
        assert_eq!(row, &expected);
        if text != "界" {
            assert!(row.is_trimmed());
            continue;
        }
        assert!(row[32].flags.contains(CellFlags::WIDE));
        assert!(row[33].flags.contains(CellFlags::WIDE_CONT));
        let clustered = row.is_clustered();
        for width in [33, 80] {
            expected.resize(usize::from(width), Cell::default());
            grid.resize(width, 1);
            assert_eq!(grid.scrollback_row(0), Some(&expected));
        }
        assert!(clustered, "the intact pair and its neighbors fit four runs");
    }
}

/// Short output in history keeps only its content: 1,000 rows of 40 characters at 200 columns
/// retain at most half their flat figure, every one is stored trimmed, and each reads back.
#[test]
fn short_rows_in_history_retain_at_most_half_their_flat_bytes() {
    let mut grid = Grid::new(200, 24);
    let history_rows = 1_000;
    let mut seed = 0;
    while grid.scrollback_len() < history_rows {
        print_short_line(&mut grid, seed, 40);
        seed += 1;
    }
    assert_eq!(grid.scrollback_len(), history_rows);
    assert_eq!(grid.scrollback_trimmed_rows(), history_rows);
    let flat_bytes = history_rows * 200 * std::mem::size_of::<Cell>();
    let history_bytes = grid.retained_amount_by_region().history.bytes;
    assert!(
        history_bytes * 2 <= flat_bytes,
        "history retained {history_bytes} bytes against a flat figure of {flat_bytes}"
    );
    for (index, row) in grid.scrollback_iter().enumerate() {
        let expected: String =
            (0..200)
                .map(|column| {
                    if column < 40 {
                        char::from(b'a' + ((index + column) % 26) as u8)
                    } else {
                        ' '
                    }
                })
                .collect();
        assert_eq!(row_text(row), expected, "history row {index}");
    }
}

/// Trimmed history whose fill is the blank a resize pads with survives a ±1 column drag: it stays
/// trimmed at each width, reads back unchanged, and its retained bytes return exactly.
#[test]
fn trimmed_history_survives_an_adjacent_resize_round_trip() {
    let mut grid = Grid::new(80, 24);
    for seed in 0..600 {
        print_short_line(&mut grid, seed, 20);
    }
    let trimmed = grid.scrollback_trimmed_rows();
    assert!(trimmed >= 500, "precondition: history must be trimmed ({trimmed} rows)");
    let history_bytes = grid.retained_amount_by_region().history.bytes;
    let texts: Vec<String> = grid.scrollback_iter().map(row_text).collect();

    grid.resize(81, 24);
    assert_eq!(grid.scrollback_trimmed_rows(), trimmed, "widening by the pad keeps the form");
    grid.resize(80, 24);

    assert_eq!(grid.scrollback_trimmed_rows(), trimmed);
    assert_eq!(grid.retained_amount_by_region().history.bytes, history_bytes);
    assert_eq!(grid.scrollback_iter().map(row_text).collect::<Vec<_>>(), texts);
}

// Eject before freezing: a visible pin would skip compaction and never exercise trimmed growth.
fn resize_trimmed_grid(prefix: &str, width: u16, tail: Cell) -> Grid {
    let mut grid = Grid::new(width, 1);
    for character in prefix.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    let start = usize::from(grid.cursor.col);
    grid.row_mut(0).fill_range(start, usize::from(width), tail);
    grid.scroll_up(1);
    assert!(grid.scrollback_row(0).unwrap().is_trimmed());
    grid
}

/// A distinct pad adds one run, not a copy of each linked tail cell. A pinned original keeps
/// its stamp and its own charge while the live history row changes width in one history pass.
#[test]
fn resize_trimmed_history_charges_runs_and_preserves_the_frozen_original() {
    let mut tail = rich_scroll_fill();
    tail.ch = ' ';
    let fat = size_of::<FatAttributes>() + tail.extras().unwrap().len();
    for (prefix, prefix_runs) in [("INFO", 4), ("shell$", 5)] {
        let mut grid = resize_trimmed_grid(prefix, 200, tail.clone());
        let original = grid.scrollback_row(0).unwrap().clone();
        let mut storage = original.storage().clone();
        let retention = grid.view_retention();
        let baseline = retention.retained_amount();
        let view = grid.freeze_view(Some(0));
        let slots = retention.retained_amount().bytes;
        let displaced = grid.retained_amount_by_region().history.bytes;
        assert_eq!(displaced, SharedLine::BYTES + (prefix.len() + 1) * size_of::<Cell>() + fat);
        let passes = || crate::grid::grid_dirty::HISTORY_PASSES.with(std::cell::Cell::get);
        for width in [201, 200, 201, 240] {
            let before = passes();
            let stamp = grid.content_seq();
            grid.resize(width, 1);
            assert_eq!(passes() - before, 1);
            let row = grid.scrollback_row(0).unwrap();
            let mut expected: Vec<_> = original.iter().cloned().collect();
            expected.resize(usize::from(width), Cell::default());
            assert!(row.iter().eq(&expected));
            storage.resize(usize::from(width), Cell::default());
            assert!(storage.iter().eq(expected));
            assert_eq!(&storage, row.storage());
            assert_eq!(grid.row_content_seq_at_abs(0), Some(stamp + 1));
            let crate::line::LineStorage::Cluster(runs) = row.storage() else {
                panic!("{prefix} at {width} columns must stay compact");
            };
            assert_eq!(runs.len(), prefix_runs + 1 + usize::from(width > 200));
            assert_eq!(runs[prefix_runs].count, 200 - prefix.len());
            assert!(runs.iter().all(|run| run.count > 0));
            assert!(runs.windows(2).all(|pair| pair[0].cell != pair[1].cell));
            assert_eq!(grid.scrollback_approx_bytes(), runs.len() * size_of::<Cluster>());
            let history = grid.retained_amount_by_region().history;
            assert_eq!(history.items, 1);
            assert_eq!(history.bytes, runs.capacity() * size_of::<Cluster>() + fat);
            assert!(runs.capacity() <= 8);
            assert_eq!(retention.retained_amount().bytes, slots + displaced);
            assert_eq!(view.row_at_abs(0), Some(&original));
            assert_eq!(view.row_content_seq_at_abs(0), Some(original.content_seq()));
        }
        drop(view);
        assert_eq!(retention.retained_amount(), baseline);
    }
}

/// Six distinct prefix cells including a wide pair use all eight runs with the tail and pad.
/// Clipping the continuation must repair the lead, and regrowth must not restore discarded cells.
#[test]
fn resize_trimmed_history_repairs_a_clipped_wide_pair() {
    let mut grid = resize_trimmed_grid("INFO界", 200, rich_scroll_fill());
    grid.resize(201, 1);
    let row = grid.scrollback_row(0).unwrap();
    assert!(row.is_clustered());
    assert_eq!(row.approx_byte_size(), 8 * size_of::<Cluster>());
    assert!(row[4].flags.contains(CellFlags::WIDE));
    assert!(row[5].flags.contains(CellFlags::WIDE_CONT));
    grid.resize(5, 1);
    assert_eq!(grid.scrollback_row(0).unwrap()[4], Cell::default());
    grid.resize(201, 1);
    let row = grid.scrollback_row(0).unwrap();
    assert_eq!(row.len(), 201);
    assert!(row.get_range(0, 4).cloned().eq("INFO".chars().map(plain)));
    assert!(row.iter().skip(4).all(|cell| *cell == Cell::default()));
    assert_eq!(row.fat_attribute_bytes(), 0);
}

/// Price the actual runs against the widened flat payload. Seven stored cells are out of bounds
/// even when repeated letters would compress to fewer than eight runs.
#[test]
fn resize_trimmed_history_respects_the_byte_floor_and_prefix_bound() {
    // Five distinct letters plus the tail and pad put the first eligible width on the byte floor.
    let cutoff = (7 * size_of::<Cluster>() + 256).div_ceil(size_of::<Cell>());
    for (prefix, width, compact) in [
        ("ABCDE", cutoff - 1, false),
        ("ABCDE", cutoff, true),
        ("prompt$", 81, false),
        ("shell$$", 201, false),
    ] {
        let tail = Cell::plain(' ', Color::Default, Color::Indexed(4), CellFlags::empty());
        let mut grid = resize_trimmed_grid(prefix, (width - 1) as u16, tail);
        let mut expected = grid.scrollback_row(0).unwrap().iter().cloned().collect::<Vec<_>>();
        expected.push(Cell::default());
        grid.resize(width as u16, 1);
        let row = grid.scrollback_row(0).unwrap();
        assert!(row.iter().eq(&expected));
        let flat = width * size_of::<Cell>();
        let bytes = grid.retained_amount_by_region().history.bytes;
        if compact {
            assert!(row.is_clustered());
            assert_eq!(bytes, 7 * size_of::<Cluster>());
            assert!(flat - bytes >= 256 && (flat - bytes) * 4 >= flat);
        } else {
            assert!(row.storage().is_flat());
            assert_eq!(bytes, flat);
        }
    }
}

/// Duplicate boxes cannot pay the inline savings floor. Charge each flat tail cell's box and marks.
#[test]
fn resize_trimmed_rich_tail_below_the_inline_floor_stays_flat() {
    let cutoff = (7 * size_of::<Cluster>() + 256).div_ceil(size_of::<Cell>());
    let width = cutoff - 1;
    let tail = rich_scroll_fill();
    let fat = size_of::<FatAttributes>() + tail.extras().unwrap().len();
    let mut grid = resize_trimmed_grid("ABCDE", (width - 1) as u16, tail.clone());
    grid.resize(width as u16, 1);
    let row = grid.scrollback_row(0).unwrap();
    let crate::line::LineStorage::Flat(cells) = row.storage() else { panic!("expected flat") };
    assert_eq!(cells.capacity(), width);
    assert!(cells[..5].iter().cloned().eq("ABCDE".chars().map(plain)));
    assert!(cells[5..width - 1].iter().all(|cell| *cell == tail));
    assert_eq!(cells[width - 1], Cell::default());
    let bytes = width * size_of::<Cell>() + (width - 1 - 5) * fat;
    assert_eq!(grid.retained_amount_by_region().history.bytes, bytes);
}

/// Public trimming can leave an empty prefix; scroll eject would compress a uniform row directly.
#[test]
fn resize_trimmed_uniform_tail_and_distinct_pad_form_two_runs() {
    use crate::line::LineStorage;
    let tail = rich_scroll_fill();
    let mut line = Line::flat_filled(200, tail.clone());
    assert!(line.try_trim().is_some());
    assert!(matches!(line.storage(), LineStorage::Trimmed { cells, .. } if cells.len() == 1));
    line.resize(201, Cell::default());
    assert_eq!(
        line.storage(),
        &LineStorage::Cluster(vec![
            Cluster { cell: tail, count: 200 },
            Cluster { cell: Cell::default(), count: 1 },
        ])
    );
}

/// Matching padding must widen a trim in place through both public resize entry points.
#[test]
fn resize_trimmed_matching_tail_keeps_the_prefix_buffer() {
    let tail = rich_scroll_fill();
    let grid = resize_trimmed_grid("INFO", 200, tail.clone());
    let mut line = grid.scrollback_row(0).unwrap().clone();
    let mut storage = line.storage().clone();
    let prefix = |storage: &crate::line::LineStorage| {
        let crate::line::LineStorage::Trimmed { cells, .. } = storage else { panic!("trimmed") };
        let marks = cells.last().unwrap().extras().unwrap();
        (cells.as_ptr(), cells.len(), cells.capacity(), marks.as_ptr())
    };
    let before = (prefix(line.storage()), prefix(&storage));
    line.resize(240, tail.clone());
    storage.resize(240, tail.clone());
    assert_eq!((prefix(line.storage()), prefix(&storage)), before);
    assert_eq!(line.len(), 240);
    assert_eq!(line[239], tail);
    assert_eq!(line.storage(), &storage);
}

/// The seven-cell prompt exceeds the six-cell prefix limit. Different padding must expand it
/// to exactly the new width, and a round trip must preserve its cells without excess capacity.
#[test]
fn widening_a_trimmed_row_with_a_coloured_fill_stores_it_flat_at_exact_width() {
    let coloured = Cell::plain(' ', Color::Default, Color::Indexed(4), CellFlags::empty());
    let mut grid = Grid::new(80, 24);
    let bottom = grid.rows - 1;
    for _ in 0..400 {
        let row = grid.row_mut(bottom);
        for (column, character) in "prompt$".chars().enumerate() {
            assert!(row.set(column, plain(character)));
        }
        row.fill_range(7, 80, coloured.clone());
        grid.scroll_up(1);
    }
    let written = grid.scrollback_trimmed_rows();
    assert!(written >= 370, "precondition: the written rows must be trimmed ({written})");
    let cells_before: Vec<Vec<Cell>> =
        grid.scrollback_iter().map(|row| row.iter().cloned().collect()).collect();

    grid.resize(81, 24);
    assert_eq!(grid.scrollback_trimmed_rows(), 0);
    for row in grid.scrollback_iter().filter(|row| !row.is_clustered()) {
        let crate::line::LineStorage::Flat(cells) = row.storage() else {
            panic!("widened rows are flat")
        };
        assert_eq!(cells.capacity(), 81, "one exact reserve, no doubling");
    }
    grid.resize(80, 24);

    let cells_after: Vec<Vec<Cell>> =
        grid.scrollback_iter().map(|row| row.iter().cloned().collect()).collect();
    assert_eq!(cells_after, cells_before);
    let flat_at_widest = grid.scrollback_len() * 81 * std::mem::size_of::<Cell>();
    assert!(grid.retained_amount_by_region().history.bytes <= flat_at_widest);
}

/// Every eject leaves a clean bottom row: flat, exactly the grid's width, every cell the scroll
/// fill, no soft wrap, and a fresh content stamp — whether the ejected row was compressed, trimmed
/// or kept flat, below history capacity and at it. Each ejected row keeps the form its shape earns.
#[test]
fn every_eject_path_leaves_a_clean_blank_row() {
    let fill = Cell::plain(' ', Color::Default, Color::Indexed(2), CellFlags::empty());
    for limit in [1_000usize, 6] {
        let mut grid = Grid::new(200, 5);
        grid.set_scrollback_limit(limit);
        let bottom = grid.rows - 1;
        for step in 0..60usize {
            write_bottom_row_kind(&mut grid, step % 3);
            grid.row_mut(bottom).set_soft_wrapped_from_previous(true);
            let seq_before = grid.content_seq();
            grid.scroll_up_with(1, fill.clone());

            let blank = grid.row(bottom);
            assert!(blank.storage().is_flat(), "limit {limit} step {step}");
            assert_eq!(blank.len(), 200);
            assert!(blank.iter().all(|cell| *cell == fill), "limit {limit} step {step}");
            assert!(!blank.soft_wrapped_from_previous());
            assert!(blank.content_seq() > seq_before);
            assert!(grid.scrollback_len() <= limit);
            // The row ejected now was written `rows - 1` scrolls ago; earlier ejects are the
            // grid's initial blank rows.
            if let Some(written_at) = step.checked_sub(usize::from(grid.rows) - 1) {
                let Some(ejected) = grid.scrollback_iter().last() else { panic!("history") };
                match written_at % 3 {
                    0 => assert!(ejected.is_clustered(), "uniform rows compress"),
                    1 => assert!(ejected.is_trimmed(), "short rows trim"),
                    _ => assert!(ejected.storage().is_flat(), "full rows stay flat"),
                }
            }
        }
    }
}

/// Scrolling creates or grows at most one row buffer per scrolled row, for uniform, trimmed, flat
/// and mixed streams, below history capacity and at it (where the recycled oldest row is never
/// rebuilt from its old cells).
#[test]
fn scrolling_takes_at_most_one_row_buffer_per_row() {
    for limit in [100_000usize, 50] {
        for pattern in [[0usize, 0, 0], [1, 1, 1], [2, 2, 2], [0, 1, 2]] {
            let mut grid = Grid::new(200, 5);
            grid.set_scrollback_limit(limit);
            let warmup = if limit == 50 { 80 } else { 0 };
            for step in 0..warmup {
                write_bottom_row_kind(&mut grid, pattern[step % 3]);
                grid.scroll_up(1);
            }
            let start = grid.row_storage_allocs();
            let scrolled = 300u64;
            for step in 0..scrolled as usize {
                write_bottom_row_kind(&mut grid, pattern[step % 3]);
                grid.scroll_up(1);
            }
            let taken = grid.row_storage_allocs() - start;
            assert!(
                taken <= scrolled,
                "limit {limit} pattern {pattern:?}: {taken} row buffers for {scrolled} rows"
            );
        }
    }
}

/// `lines_scrolled` counts every full-screen scroll, with or without history, and ignores a proper
/// sub-region scroll. Each screen keeps its own count: an alternate screen counts from far past the
/// primary's and every earlier alternate screen's, and leaving it restores the primary's, so an
/// image anchored on one screen is never drawn on the other.
#[test]
fn lines_scrolled_counts_full_screen_scrolls_only() {
    let mut grid = Grid::new(4, 3);
    assert_eq!(grid.lines_scrolled(), 0);
    grid.scroll_up(2);
    assert_eq!(grid.lines_scrolled(), 2, "rows entering history count");
    grid.set_scrollback_limit(0);
    grid.scroll_up(1);
    assert_eq!(grid.lines_scrolled(), 3, "rows dropped without history count");
    // A region equal to the whole screen is a full-screen scroll; a smaller one is not.
    grid.scroll_region_up(0, 2, 1);
    assert_eq!(grid.lines_scrolled(), 4);
    grid.scroll_region_up(1, 2, 1);
    assert_eq!(grid.lines_scrolled(), 4, "a sub-region scroll does not move images");
    grid.enter_alt_screen();
    let first_alt = grid.lines_scrolled();
    assert_eq!(first_alt, 4 + Grid::ALT_SCREEN_SCROLL_GAP, "the alternate screen counts apart");
    grid.scroll_up(2);
    let first_alt_end = grid.lines_scrolled();
    grid.leave_alt_screen();
    assert_eq!(grid.lines_scrolled(), 4, "the primary screen's count is restored unchanged");
    assert!(
        first_alt > grid.lines_scrolled(),
        "alternate-screen images are past the primary count"
    );
    grid.enter_alt_screen();
    assert!(
        grid.lines_scrolled() >= first_alt_end + Grid::ALT_SCREEN_SCROLL_GAP,
        "a later alternate screen starts past the earlier one's images"
    );
}

/// A tall scroll stores every row history can hold and counts the rest, so `lines_scrolled` and
/// history stay in step for earlier images.
#[test]
fn a_tall_scroll_stores_what_history_holds_and_counts_the_rest() {
    let mut grid = Grid::new(4, 3);
    grid.set_scrollback_limit(2);
    grid.scroll_up_counting(10, Cell::default());
    assert_eq!(grid.lines_scrolled(), 10);
    assert_eq!(grid.scrollback_len(), 2, "history holds its limit");
    let mut wide = Grid::new(4, 3);
    wide.scroll_up_counting(10, Cell::default());
    assert_eq!(wide.lines_scrolled(), 10);
    assert_eq!(wide.scrollback_len(), 10, "every row enters history when it fits");
}
