//! Compare the parser's retained grid with the same rows trimmed, and with the same ejections
//! without batch maintenance.

#![warn(clippy::min_ident_chars)]

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use sonicterm_grid::grid::{Cell, CellFlags, Color, Grid, UnderlineStyle};
use sonicterm_grid::hyperlink::HyperlinkId;
use sonicterm_grid::line::{Line, LineStorage};
use sonicterm_render_model::kitty_placeholder::{decode_row, PlaceholderRun};
use sonicterm_ui::search::{find_in_grid, find_regex_in_grid};
use sonicterm_ui::selection::Selection;
use sonicterm_vt::vt::{CaptureStagingPool, Parser};

#[path = "../../sonicterm-grid/tests/support/heap_counter.rs"]
mod heap_counter;
#[path = "../../sonicterm-grid/tests/support/history_rows.rs"]
mod history_rows;
use heap_counter::{alloc_events, live, PEAK};
use history_rows::{
    share_letters, share_style, write_row, BUILD, BUILD_COLOR, COLUMNS, DEPTH, EDITOR, ROWS, SHELL,
};

fn check_heap(grid: &Grid, before: isize) -> usize {
    let owned = grid.retained_amount();
    assert_eq!(grid.retained_amount_by_region().total(), owned);
    let bytes = owned.bytes + grid.view_retention().retained_amount().bytes;
    assert_eq!(live() - before, bytes as isize);
    bytes
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Path {
    /// The smallest of flat, trimmed and run storage for each row, with no byte codes at all.
    Runs,
    /// What a row becomes as it leaves the screen, with no maintenance after it.
    Eject,
    /// The same ejections through the parser, which runs a cold pass after each batch.
    Parser,
}

/// Store the flat `line` as whichever of a trim and any number of runs holds fewer bytes.
fn store_without_codes(line: &mut Line) {
    let mut runs = LineStorage::cluster_from_flat(line.as_flat_slice());
    if let LineStorage::Cluster(clusters) = &mut runs {
        clusters.shrink_to_fit();
    }
    drop(line.compress_releasing().or_else(|| line.try_trim()));
    let bytes = runs.approx_capacity_byte_size() + runs.fat_attribute_bytes();
    if bytes < line.approx_capacity_byte_size() + line.fat_attribute_bytes() {
        let LineStorage::Cluster(clusters) = runs else { unreachable!("built as runs") };
        *line = Line::from_clusters(clusters);
    }
}

/// Make the cells that rows share for a build line's color and for letters beyond ASCII, before a test measures.
fn share_build_style() {
    share_letters(EDITOR);
    share_style(&Cell::plain('x', BUILD_COLOR, Color::Default, CellFlags::empty()));
}

// SU on the full region calls the same scroll_up_with as the direct grid controls.
// Drop the parsers before measuring so only the complete grid families count.
fn corpus(lines: &[&str], path: Path) -> (Grid, usize) {
    share_build_style();
    let before = live();
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(COLUMNS, ROWS), None, CaptureStagingPool::new());
    parser.grid_mut().set_scrollback_limit(DEPTH);
    for start in (0..DEPTH).step_by(usize::from(ROWS)) {
        for row in 0..ROWS {
            write_row(parser.grid_mut(), row, lines[(start + usize::from(row)) % lines.len()]);
            // Take the same mutable borrow on every path so all content stamps match.
            let line = parser.grid_mut().row_mut(row);
            if path == Path::Runs {
                store_without_codes(line);
            }
        }
        if path == Path::Parser {
            let (taken, events, replies) = parser.advance_with_replies(b"\x1b[24S");
            assert_eq!(taken, 5);
            assert!(events.is_empty() && replies.is_empty());
        } else {
            parser.grid_mut().scroll_up(ROWS);
        }
        drop(parser.grid_mut().freeze_view(Some(start as u64)));
    }
    let grid = std::mem::replace(parser.grid_mut(), Grid::new(1, 1));
    drop(parser);
    assert_eq!(grid.scrollback_len(), DEPTH);
    assert_eq!((grid.scrollback_evicted(), grid.budget_trimmed_rows()), (0, 0));
    let bytes = check_heap(&grid, before);
    (grid, bytes)
}

/// The baseline stores each row in its best runs or trim, not just flat cells. Read every column in
/// both directions and keep the exact same stamps, geometry and header population. Packing at eject
/// reaches the saving on its own, the cold pass never gives it back, and the hot rows keep the form
/// the eject gave them.
#[test]
fn cold_history_equal_content_saves_a_fifth_including_indexes() {
    let mixed = [BUILD, SHELL, EDITOR].concat();
    share_build_style();
    for lines in [mixed.as_slice(), EDITOR, BUILD, SHELL] {
        let before = live();
        let (direct, original) = corpus(lines, Path::Runs);
        let (eject, ejected) = corpus(lines, Path::Eject);
        let (cold, retained) = corpus(lines, Path::Parser);
        assert!(!direct.scrollback_iter().any(|row| row.storage().is_flat()));
        assert_eq!(cold.scrollback_capacity(), direct.scrollback_capacity());
        assert_eq!(cold.revision(), direct.revision());
        assert_eq!(cold.content_seq(), direct.content_seq());
        assert_eq!(cold.dirty_generation(), direct.dirty_generation());
        assert_eq!(size_of::<Cell>(), 24);
        let reads = alloc_events();
        for index in 0..DEPTH as u64 + u64::from(ROWS) {
            let expected = direct.row_at_abs(index).unwrap();
            let actual = cold.row_at_abs(index).unwrap();
            assert_eq!(actual, expected, "row {index}");
            assert_eq!(eject.row_at_abs(index), Some(expected), "ejected row {index}");
            assert_eq!(cold.row_content_seq_at_abs(index), direct.row_content_seq_at_abs(index));
            assert!(actual.get_range(1, 119).rev().eq(expected.get_range(1, 119).rev()));
            for (column, cell) in expected.iter().enumerate() {
                assert_eq!(actual.get(column), Some(cell));
            }
        }
        assert_eq!(alloc_events(), reads, "borrowed scans cannot decode a row buffer");
        assert_eq!(
            cold.scrollback_row(DEPTH - 1).unwrap().storage(),
            eject.scrollback_row(DEPTH - 1).unwrap().storage()
        );
        assert!(retained * 5 <= original * 4, "{retained} vs {original}");
        assert!(retained <= ejected, "{retained} vs {ejected}");
        drop((direct, eject, cold));
        assert_eq!(live(), before);
        // Print outside the measurement: stderr capture can allocate its own buffer.
        eprintln!(
            "cold_history rows={DEPTH} first={:?} runs={original} ejected={ejected} cold={retained}",
            lines[0]
        );
    }
}

/// No-hit search isolates scratch from result storage. The bound covers the entire matcher
/// and transient grid allocations, including a buffer freed before the operation returns.
#[test]
fn cold_history_search_and_resize_never_expand_the_history() {
    share_build_style();
    let before = live();
    let (mut grid, retained) = corpus(EDITOR, Path::Parser);
    let limit = 64 * usize::from(COLUMNS) * size_of::<Cell>();
    let start = live();
    PEAK.set(start);
    assert!(find_in_grid(&grid, "absent-needle", true).is_empty());
    assert!(PEAK.get() - start <= limit as isize);
    assert_eq!(check_heap(&grid, before), retained);
    let hits = find_in_grid(&grid, "café", true);
    let regex = find_regex_in_grid(&grid, "cafe\u{301}", true).unwrap();
    assert_eq!(hits.len(), DEPTH / EDITOR.len());
    assert_eq!(hits, regex);
    for (index, hit) in hits.iter().enumerate() {
        assert_eq!(hit.row as usize, index * EDITOR.len() + 4);
        assert_eq!((hit.col_start, hit.col_end), (17, 21));
    }
    drop((hits, regex));
    // The first row holds two dozen wide characters and still costs a fraction of its cells.
    assert!(packed(&grid, 0));
    let first_bytes = grid.scrollback_row(0).unwrap().approx_capacity_byte_size();
    assert!(first_bytes * 2 < usize::from(COLUMNS) * size_of::<Cell>(), "{first_bytes} bytes");
    // The tail-only drag must not build even a transient full-history cache.
    let start = live();
    PEAK.set(start);
    grid.resize(COLUMNS - 1, ROWS);
    grid.resize(COLUMNS, ROWS);
    // The rows move to a new ring of slots. No row is expanded for it.
    let ring = DEPTH * size_of::<Line>();
    assert!(PEAK.get() - start <= (limit + ring) as isize);
    assert!(check_heap(&grid, before) <= retained + limit);
    // Narrow the screen until a wide character no longer fits on the first row, then widen it. The rows
    // stay packed meanwhile, and the text comes back whole.
    let text = |grid: &Grid| {
        let mut hasher = DefaultHasher::new();
        grid.scrollback_iter().for_each(|row| row.hash(&mut hasher));
        hasher.finish()
    };
    grid.set_scrollback_limit(16 * DEPTH);
    let whole = text(&grid);
    let edge = grid
        .scrollback_row(0)
        .unwrap()
        .iter()
        .position(|cell| cell.flags.contains(CellFlags::WIDE))
        .unwrap();
    let start = live();
    PEAK.set(start);
    grid.resize(edge as u16 + 1, ROWS);
    assert_eq!(grid.scrollback_row(0).unwrap()[edge], Cell::default());
    assert_eq!(grid.scrollback_row(1).unwrap()[0].flags, CellFlags::WIDE);
    assert!(grid.scrollback_len() > DEPTH);
    // Most rows are made anew, one at a time: as cells all of them would take four times `retained`.
    assert!((PEAK.get() - start) as usize <= retained / 2);
    let start = live();
    PEAK.set(start);
    grid.resize(COLUMNS, ROWS);
    assert!((PEAK.get() - start) as usize <= retained / 2);
    assert!(check_heap(&grid, before) <= retained);
    assert_eq!(grid.scrollback_len(), DEPTH);
    assert_eq!(text(&grid), whole);
}

/// Pinned cold rows stay shared until a real edit; eviction transfers their charge exactly once.
/// Equal glyphs with different prompt flags, links or styles must not alias in the dictionary.
#[test]
fn cold_history_frozen_rich_rows_survive_partial_eviction_and_grid_drop() {
    share_style(&Cell::plain('x', Color::Default, Color::Default, CellFlags::PROMPT_INPUT));
    let text = "aaaa 中文 cafe\u{301} https://example.org/aaaa";
    share_letters(&[text]);
    let before = live();
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(120, 3), None, CaptureStagingPool::new());
    parser.grid_mut().set_scrollback_limit(DEPTH);
    for index in 0..1024 {
        write_row(parser.grid_mut(), 0, text);
        let row = parser.grid_mut().row_mut(0);
        row[0].flags.insert(CellFlags::PROMPT_INPUT);
        row[1].set_hyperlink(Some(HyperlinkId(index + 1)));
        row[2].set_underline_style(UnderlineStyle::Curly);
        row[3].set_hyperlink(Some(HyperlinkId(index + 2)));
        parser.advance(b"\x1b[S");
    }
    let mut grid = std::mem::replace(parser.grid_mut(), Grid::new(1, 1));
    drop(parser);
    let lease = grid.view_retention();
    let first = grid.freeze_view(Some(63));
    let second = grid.freeze_view(Some(63));
    check_heap(&grid, before);
    let old = first.row_at_abs(63).unwrap();
    assert!(std::ptr::eq(old, grid.scrollback_row(63).unwrap()));
    assert!(
        old.approx_capacity_byte_size()
            < grid.scrollback_row(1023).unwrap().approx_capacity_byte_size()
    );
    assert!(old[0].flags.contains(CellFlags::PROMPT_INPUT));
    assert_eq!(old[1].hyperlink(), Some(HyperlinkId(64)));
    assert_eq!(old[2].underline_style(), UnderlineStyle::Curly);
    assert_eq!(old[3].hyperlink(), Some(HyperlinkId(65)));
    assert!(old.iter().any(|cell| cell.extras() == Some("\u{301}")));
    let stamp = first.row_content_seq_at_abs(63);
    grid.set_scrollback_limit(960);
    assert_eq!(grid.scrollback_evicted(), 64);
    check_heap(&grid, before);
    grid.resize(122, 3);
    check_heap(&grid, before);
    grid.enter_alt_screen();
    check_heap(&grid, before);
    grid.leave_alt_screen();
    check_heap(&grid, before);
    assert_eq!(first.row_content_seq_at_abs(63), stamp);
    assert_eq!(first.row_at_abs(64).unwrap().len(), 120);
    assert_eq!(grid.scrollback_row(0).unwrap().len(), 122);
    drop(grid);
    assert_eq!(live() - before, lease.retained_amount().bytes as isize);
    drop(first);
    assert_eq!(second.row_at_abs(63).unwrap()[1].hyperlink(), Some(HyperlinkId(64)));
    assert_eq!(live() - before, lease.retained_amount().bytes as isize);
    drop((second, lease));
    assert_eq!(live(), before);
}

fn packed(grid: &Grid, index: usize) -> bool {
    matches!(grid.scrollback_row(index).unwrap().storage(), LineStorage::Packed { .. })
}

/// Write shell text whose first cell is a colored letter beyond ASCII, which no shared table has. Such a row
/// is trimmed as it leaves the screen, so it is packed only once a cold pass visits it.
fn write_colored_start(grid: &mut Grid, row: u16) {
    write_row(grid, row, SHELL[0]);
    let start = &mut grid.row_mut(row)[0];
    (start.ch, start.fg) = ('é', Color::Indexed(1));
}

/// One SU creates three full cold blocks in one parser turn. A turn that floods history packs only
/// a few rows; each later pass must visit exactly the oldest remaining block, not the entire backlog
/// or the same rows twice, and report whether any are left.
#[test]
fn cold_history_batch_cap_limits_one_parser_turn() {
    let mut grid = Grid::new(COLUMNS, 448);
    for row in 0..448 {
        write_colored_start(&mut grid, row);
    }
    let mut parser = Parser::new_with_staging_pool(grid, None, CaptureStagingPool::new());
    parser.advance(b"\x1b[448S");
    let grid = parser.grid_mut();
    assert_eq!(grid.scrollback_len(), 448);
    for (expected, more_left) in [(8, true), (72, true), (136, false), (192, false), (192, false)] {
        for index in 0..448 {
            assert_eq!(packed(grid, index), index < expected, "cut {expected}, row {index}");
        }
        assert_eq!(grid.compact_cold_history(), more_left, "after cut {expected}");
    }
}

/// All these rows are profitable and unpinned, and their colored accent leaves them to the cold pass.
/// Check the entire hot suffix, not just its last row.
#[test]
fn cold_history_hot_window_keeps_exactly_the_newest_256_rows() {
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(COLUMNS, ROWS), None, CaptureStagingPool::new());
    parser.grid_mut().set_scrollback_limit(DEPTH);
    let screens = DEPTH / usize::from(ROWS);
    for _ in 0..screens {
        for row in 0..ROWS {
            write_colored_start(parser.grid_mut(), row);
        }
        parser.advance(format!("\x1b[{ROWS}S").as_bytes());
    }
    let grid = parser.grid();
    let kept = screens * usize::from(ROWS);
    assert_eq!(grid.scrollback_len(), kept);
    for index in 0..kept {
        assert_eq!(packed(grid, index), index < kept - 256, "row {index}");
    }
}

/// The blank rows around the only pinned candidate are packed already and require no allocation. An
/// eligible row just beyond this block proves the cursor actually crossed the pin without returning
/// to it.
#[test]
fn cold_history_pinned_row_is_skipped_without_detach_or_copy() {
    let before = live();
    let mut grid = Grid::new(COLUMNS, 1);
    for index in 0..321 {
        if matches!(index, 31 | 64) {
            write_colored_start(&mut grid, 0);
        }
        grid.scroll_up(1);
    }
    let view = grid.freeze_view(Some(31));
    let pinned = view.row_at_abs(31).unwrap();
    assert!(pinned.is_trimmed());
    let lease = grid.view_retention();
    let charge = lease.retained_amount();
    let bytes = check_heap(&grid, before);
    let events = alloc_events();
    grid.compact_cold_history();
    assert_eq!(alloc_events(), events);
    assert!(std::ptr::eq(pinned, grid.scrollback_row(31).unwrap()));
    assert_eq!(view.row_content_seq_at_abs(31), grid.row_content_seq_at_abs(31));
    assert_eq!(lease.retained_amount(), charge);
    assert_eq!(check_heap(&grid, before), bytes);
    assert!(!packed(&grid, 64));
    drop(view);
    grid.compact_cold_history();
    assert!(!packed(&grid, 31));
    assert!(packed(&grid, 64));
    check_heap(&grid, before);
}

fn wrapped_history() -> Grid {
    let mut grid = Grid::new(40, 4);
    // An actual right-margin wrap, including the final space, not an injected flag.
    for character in "alpha ".repeat(6).chars().chain("end beta beta beta cafe\u{301} 界".chars())
    {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    write_row(&mut grid, 2, "hard hard hard hard");
    write_row(&mut grid, 3, "image image image image image");
    let row = grid.row_mut(3);
    for column in 0..3 {
        let mut cell =
            Cell::plain('\u{10EEEE}', Color::Rgb(10, 11, 12), Color::Default, CellFlags::empty());
        cell.set_underline_color(Some(Color::Rgb(0, 1, if column == 2 { 3 } else { 2 })));
        if column != 1 {
            // Kitty's table maps these three marks to row 2, column 5 and high byte 7.
            cell.set_extras(Some("\u{030e}\u{033d}\u{033f}".into()));
        }
        row[column] = cell;
    }
    grid.scroll_up(4);
    grid.scroll_up_counting(256, Cell::default());
    grid
}

/// Dictionary equality must include underline color and marks. The middle placeholder
/// inherits its coordinates; changing only the placement must start a separate run.
#[test]
fn cold_history_kitty_placeholder_decode_preserves_style_and_inheritance() {
    let direct = wrapped_history();
    let mut grid = wrapped_history();
    grid.compact_cold_history();
    assert!(packed(&grid, 3));
    let view = grid.freeze_view(Some(0));
    let original = direct.scrollback_row(3).unwrap();
    let row = view.row_at_abs(3).unwrap();
    let decode = |line: &sonicterm_grid::line::Line| decode_row((0u16..).zip(line.iter()));
    assert_eq!(row, original);
    assert_eq!(row[0].underline_color(), Some(Color::Rgb(0, 1, 2)));
    assert_eq!(row[2].underline_color(), Some(Color::Rgb(0, 1, 3)));
    let first = PlaceholderRun {
        image_id: 0x070a_0b0c,
        placement_id: 0x0102,
        grid_col: 0,
        image_row: 2,
        image_col: 5,
        cell_count: 2,
    };
    assert_eq!(
        decode(original),
        [first, PlaceholderRun { placement_id: 0x0103, grid_col: 2, cell_count: 1, ..first }]
    );
    assert_eq!(decode(row), decode(original));
}

/// A wrap retains the space at the right margin, a hard break adds a newline, and word
/// and partial multi-row selection must extract exactly the same cells as unpacked history.
#[test]
fn cold_history_selection_keeps_wrap_provenance_words_and_ranges() {
    let direct = wrapped_history();
    let mut grid = wrapped_history();
    grid.compact_cold_history();
    for index in 0..3 {
        let row = grid.scrollback_row(index).unwrap();
        // Its few characters beyond ASCII may already have a shared place, which is smaller still.
        assert!(matches!(row.storage(), LineStorage::Packed { .. } | LineStorage::Colored(_)));
        assert_eq!(row.soft_wrapped_from_previous(), index == 1);
        assert_eq!(Some(row), direct.scrollback_row(index));
        assert_eq!(
            grid.row_content_seq_at_abs(index as u64),
            direct.row_content_seq_at_abs(index as u64)
        );
    }
    let word = |source: &Grid| Selection::word_at(source, 1, 2).as_text(source);
    assert_eq!(word(&direct), "beta");
    assert_eq!(word(&grid), word(&direct));
    let mut range = Selection::new(0, 36);
    range.extend(2, 3);
    assert_eq!(range.as_text(&direct), "end beta beta beta cafe\u{301} 界\nhard");
    assert_eq!(range.as_text(&grid), range.as_text(&direct));
    range.extend(1, 3);
    assert_eq!(range.as_text(&grid), "end beta");
    assert_eq!(range.as_text(&grid), range.as_text(&direct));
}

/// Packed rows wrap to the same rows as unpacked ones, and links and combining marks go with their
/// characters. Compare each cell at both widths, and require every link to stay reachable.
#[test]
fn cold_history_resize_matches_unpacked_rows_and_keeps_their_attributes() {
    let build = || {
        let mut grid = Grid::new(COLUMNS, 1);
        grid.set_scrollback_limit(4096);
        for index in 0..384 {
            write_row(
                &mut grid,
                0,
                "prefix prefix prefix 界 cafe\u{301} https://example.org/clipped",
            );
            let row = grid.row_mut(0);
            row[0].fg = Color::Indexed(index as u8);
            row[1].set_hyperlink(Some(HyperlinkId(41)));
            row[2].set_extras(Some("\u{308}".into()));
            row[3].set_underline_color(Some(Color::Rgb(1, 2, 3)));
            grid.scroll_up(1);
        }
        grid
    };
    let mut direct = build();
    let mut cold = build();
    cold.compact_cold_history();
    cold.compact_cold_history();
    assert!((0..128).all(|index| packed(&cold, index)));
    let mut links = HashSet::new();
    cold.collect_live_hyperlinks(&mut links);
    assert_eq!(links, HashSet::from([HyperlinkId(7), HyperlinkId(41)]));
    let original = direct.scrollback_row(0).unwrap().clone();
    let edge = original.iter().position(|cell| cell.flags.contains(CellFlags::WIDE)).unwrap();
    assert!(original.iter().any(|cell| cell.extras() == Some("\u{301}")));
    // At the first width a wide character no longer fits on its row, so the text takes several rows.
    let mut narrow_rows = 0;
    for width in [edge as u16 + 1, COLUMNS] {
        direct.resize(width, 1);
        cold.resize(width, 1);
        assert_eq!(cold.scrollback_len(), direct.scrollback_len());
        for (index, row) in cold.scrollback_iter().enumerate() {
            let expected = direct.scrollback_row(index).unwrap();
            assert_eq!(row, expected, "width {width}, row {index}");
            assert_eq!(row.fat_attribute_bytes(), expected.fat_attribute_bytes());
            assert_eq!(
                cold.row_content_seq_at_abs(index as u64),
                direct.row_content_seq_at_abs(index as u64)
            );
        }
        links.clear();
        cold.collect_live_hyperlinks(&mut links);
        assert_eq!(links, HashSet::from([HyperlinkId(7), HyperlinkId(41)]));
        assert!(packed(&cold, 0));
        narrow_rows = narrow_rows.max(cold.scrollback_len());
    }
    assert!(narrow_rows > 384);
    assert_eq!(cold.scrollback_len(), 384);
    assert_eq!(cold.scrollback_row(0), Some(&original));
}
