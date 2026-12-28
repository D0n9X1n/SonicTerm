//! What a row becomes as it leaves the screen, and the blank row its buffers leave behind.
use super::*;
use crate::grid::grid_test_support::{is_packed, plain, tinted};
use crate::line::Cluster;
use sonicterm_types::FatAttributes;
use std::mem::size_of;

/// Rewrite the bottom visible row as one of five eject shapes. Colored rows: 0 uniform (compresses),
/// 1 thirty letters then blanks (trims), 2 a letter in every column (stays flat). Default ones: 3
/// thirty letters then blanks, 4 a letter in every column (both pack).
fn write_bottom_row_kind(grid: &mut Grid, kind: usize) {
    let cols = usize::from(grid.cols);
    let bottom = grid.rows - 1;
    let row = grid.row_mut(bottom);
    let cell = if kind < 3 { tinted } else { plain };
    let letters = match kind {
        0 => 0,
        1 | 3 => 30,
        _ => cols,
    };
    for column in 0..letters {
        assert!(row.set(column, cell(char::from(b'a' + (column % 26) as u8))));
    }
    row.fill_range(letters, cols, if kind == 0 { cell('=') } else { Cell::default() });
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
    // Public trimming still returns the reusable fill copies, even for a profitable run row. Only
    // the one fill cell that moved into the trim is missing.
    let mut trimmed = original.clone();
    let released = trimmed.try_trim().unwrap();
    assert!(trimmed.is_trimmed() && released.len() == 79);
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
    // Narrower and wider again, the row holds the same cells, and the view keeps its own.
    grid.resize(23, 1);
    grid.resize(80, 1);
    assert_eq!(grid.scrollback_row(1), Some(&original));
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
        row.fill_range(0, prefix - 2, tinted('a'));
        row[prefix - 2] = tinted('b');
        row[prefix - 1] = tinted('c');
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
        let mut linked = tinted('x');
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
    // Enough marks to leave the box, so each repeated cell owns two allocations.
    let mark = &*"\u{0301}".repeat(12);
    let repeated = size_of::<FatAttributes>() + mark.len();
    let trimmed = 11 * size_of::<Cell>() + 9 * repeated + size_of::<FatAttributes>();
    let runs = 3 * size_of::<Cluster>() + repeated + size_of::<FatAttributes>();
    let saving = trimmed - runs;
    assert!(saving >= 256 && saving * 4 > trimmed);
    let cutoff = saving * 4 - trimmed;
    for extra_bytes in [cutoff + 2, cutoff] {
        let mut grid = Grid::new(80, 1);
        let mut linked = tinted('x');
        linked.set_hyperlink(Some(HyperlinkId(7)));
        linked.set_extras(Some(mark.into()));
        assert_eq!(linked.rare_heap_bytes(), repeated);
        let row = grid.row_mut(0);
        row.fill_range(0, 9, linked);
        let extras = "\u{0301}".repeat(extra_bytes / 2);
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
    let mut linked = tinted('x');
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

/// A two-column glyph beside a repeated prefix must read and resize like the flat row, packed or as
/// runs. Ordinary text and a fifth run remain trimmed even when a colored prefix has long repeats.
#[test]
fn cold_history_eject_keeps_text_and_wide_boundaries() {
    let texts = ["ordinary text", "bcd", "界"];
    for (text, packs) in texts.into_iter().flat_map(|text| [(text, false), (text, true)]) {
        let mut grid = Grid::new(80, 1);
        grid.row_mut(0).fill_range(0, 32, if packs { plain('a') } else { tinted('a') });
        grid.goto(0, 32);
        for character in text.chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
        let mut expected = grid.row(0).clone();
        grid.scroll_up(1);
        let row = grid.scrollback_row(0).unwrap();
        assert_eq!(row, &expected);
        assert_eq!(is_packed(row), packs, "{text}");
        if text != "界" {
            assert!(packs || row.is_trimmed());
            continue;
        }
        assert!(row[32].flags.contains(CellFlags::WIDE));
        assert!(row[33].flags.contains(CellFlags::WIDE_CONT));
        let clustered = row.is_clustered();
        for width in [34, 80] {
            expected.resize(usize::from(width), Cell::default());
            grid.resize(width, 1);
            assert_eq!(grid.scrollback_row(0), Some(&expected));
        }
        assert!(packs || clustered, "the intact pair and its neighbors fit four runs");
    }
}

/// Every eject leaves a clean bottom row: flat, exactly the grid's width, every cell the scroll
/// fill, no soft wrap, and a fresh content stamp — whether the ejected row was compressed, trimmed,
/// packed or kept flat, below history capacity and at it. Each ejected row keeps the form its shape
/// earns, whichever form the row evicted for it had.
#[test]
fn every_eject_path_leaves_a_clean_blank_row() {
    let fill = Cell::plain(' ', Color::Default, Color::Indexed(2), CellFlags::empty());
    for limit in [1_000usize, 6] {
        let mut grid = Grid::new(200, 5);
        grid.set_scrollback_limit(limit);
        let bottom = grid.rows - 1;
        for step in 0..60usize {
            write_bottom_row_kind(&mut grid, step % 5);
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
                match written_at % 5 {
                    0 => assert!(ejected.is_clustered(), "uniform rows compress"),
                    1 => assert!(ejected.is_trimmed(), "short colored rows trim"),
                    2 => assert!(ejected.storage().is_flat(), "full colored rows stay flat"),
                    _ => assert!(is_packed(ejected), "default text packs"),
                }
            }
        }
    }
}

/// Scrolling creates or grows at most one row buffer per scrolled row, for uniform, trimmed, flat,
/// packed and mixed streams, below history capacity and at it (where the recycled oldest row is never
/// rebuilt from its old cells). A steady stream of default text at capacity needs none at all.
#[test]
fn scrolling_takes_at_most_one_row_buffer_per_row() {
    for limit in [100_000usize, 50] {
        for pattern in
            [[0usize, 0, 0], [1, 1, 1], [2, 2, 2], [0, 1, 2], [3, 3, 3], [4, 4, 4], [3, 0, 2]]
        {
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
            if limit == 50 && matches!(pattern, [3, 3, 3] | [4, 4, 4]) {
                assert_eq!(taken, 0, "pattern {pattern:?} reuses the evicted row's buffers");
            }
        }
    }
}
