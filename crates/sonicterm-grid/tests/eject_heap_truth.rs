//! What rows leaving the screen allocate, and whether the ledger still equals the heap afterwards.
//!
//! Every count here is of the calling thread alone, so these tests need no lock between them.

#![warn(clippy::min_ident_chars)]

use sonicterm_grid::grid::{Cell, CellFlags, Color, Grid, GridView, UnderlineStyle};
use sonicterm_grid::hyperlink::HyperlinkId;
use sonicterm_grid::line::{shared_table_bytes, Line, LineStorage};

#[path = "support/heap_counter.rs"]
mod heap_counter;
use heap_counter::{alloc_events, live, PEAK};
#[path = "support/grid_ops.rs"]
mod grid_ops;
use grid_ops::GridPair;

/// Bytes `grid` says it and its views hold.
fn charged(grid: &Grid) -> usize {
    let owned = grid.retained_amount();
    assert_eq!(owned, grid.retained_amount_by_region().total());
    owned.bytes + grid.view_retention().retained_amount().bytes
}

/// `grid` and its views are all that was allocated since `baseline`, down to the byte.
fn check_heap(grid: &Grid, baseline: isize) {
    assert_eq!(live() - baseline, charged(grid) as isize);
}

/// A plain cell holding `character`.
fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// A colored cell whose letter is `character` moved beyond ASCII, so that no shared table has it. A row that
/// starts or ends with one never packs as it leaves the screen.
fn tinted(character: char) -> Cell {
    let letter = char::from_u32(character as u32 + 0x100).expect("a letter of Latin Extended-A");
    Cell::plain(letter, Color::Indexed(1), Color::Default, CellFlags::empty())
}

/// Whether `line` is stored as byte codes.
fn is_packed(line: &Line) -> bool {
    matches!(line.storage(), LineStorage::Packed { .. })
}

/// Rewrite the bottom visible row in place as one of six eject shapes. Colored: 0 uniform
/// (compresses), 1 thirty letters then blanks (trims), 2 a letter in every column (stays flat).
/// Default text, which packs: 3 thirty letters then blanks, 4 a letter in every column, 5 thirty
/// letters with six colored ones among them. Writing cells without rare attributes over others
/// allocates nothing.
fn write_bottom_row_kind(grid: &mut Grid, kind: usize) {
    let cols = usize::from(grid.cols);
    let bottom = grid.rows - 1;
    let row = grid.row_mut(bottom);
    let letters = match kind {
        0 => 0,
        1 | 3 | 5 => 30,
        _ => cols,
    };
    for column in 0..letters {
        let colored = kind < 3 || (kind == 5 && column % 5 == 4);
        let cell = if colored { tinted } else { plain };
        row.set(column, cell(char::from(b'a' + (column % 26) as u8)));
    }
    row.fill_range(letters, cols, if kind == 0 { tinted('=') } else { Cell::default() });
}

/// A 200x50 grid whose history is at its limit, filled with rows of the given kinds.
fn grid_at_history_capacity(pattern: [usize; 3]) -> Grid {
    let mut grid = Grid::new(200, 50);
    let mut step = 0;
    loop {
        write_bottom_row_kind(&mut grid, pattern[step % 3]);
        let before = grid.scrollback_len();
        grid.scroll_up(1);
        step += 1;
        if grid.scrollback_len() == before && before > 0 {
            // When: one more scroll did not grow history, it is at its limit.
            break;
        }
    }
    grid
}

/// Scroll `rows` rows of the given kinds, writing each outside the measured window, and return the
/// allocation events counted inside `scroll_up_with` alone.
fn measured_scrolls(
    grid: &mut Grid,
    pattern: [usize; 3],
    rows: usize,
    fills: &mut Vec<Cell>,
) -> usize {
    let mut events = 0;
    for step in 0..rows {
        write_bottom_row_kind(grid, pattern[step % 3]);
        let fill = fills.pop().unwrap_or_default();
        let before = alloc_events();
        grid.scroll_up_with(1, fill);
        events += alloc_events() - before;
    }
    events
}

/// An all-uniform stream at history capacity takes at most one allocation per scrolled row: the
/// ejected row's released buffer becomes the blank row, and the oldest row is dropped rather than
/// rebuilt from its cells.
#[test]
fn a_uniform_stream_at_capacity_allocates_at_most_once_per_row() {
    let mut grid = grid_at_history_capacity([0, 0, 0]);
    let rows = 3_000;
    let mut fills = Vec::new();
    let events = measured_scrolls(&mut grid, [0, 0, 0], rows, &mut fills);
    assert!(events <= rows, "{events} allocation events for {rows} scrolled uniform rows");
}

/// Pin: a stream cycling trimmed, compressed and flat ejects at capacity, with a plain fill, also
/// stays within one allocation per scrolled row.
#[test]
fn a_mixed_stream_at_capacity_allocates_at_most_once_per_row() {
    let mut grid = grid_at_history_capacity([1, 0, 2]);
    let rows = 3_000;
    let mut fills = Vec::new();
    let events = measured_scrolls(&mut grid, [1, 0, 2], rows, &mut fills);
    assert!(events <= rows, "{events} allocation events for {rows} scrolled mixed rows");
}

/// Steady default text at history capacity allocates nothing at all, with or without some styled
/// cells: each arriving row packs into the buffers of the row it evicts, and its own becomes the
/// blank. The ledger still equals the heap, so no reused buffer is charged at the wrong capacity.
#[test]
fn a_packed_stream_at_capacity_reuses_every_buffer() {
    for pattern in [[3, 3, 3], [4, 4, 4], [5, 5, 5]] {
        let baseline = live();
        let mut grid = grid_at_history_capacity(pattern);
        let rows = 3_000;
        // One whole pass replaces the grid's initial blank rows, whose buffers are too small.
        let mut fills = Vec::new();
        let depth = grid.scrollback_len();
        measured_scrolls(&mut grid, pattern, depth, &mut fills);
        let events = measured_scrolls(&mut grid, pattern, rows, &mut fills);
        assert_eq!(events, 0, "pattern {pattern:?} over {rows} rows");
        check_heap(&grid, baseline);
    }
}

/// A row that packs where the evicted one had another form, or codes of a very different length,
/// needs at most its header, codes and palette, and nothing else. They count as one row buffer, and
/// the ledger equals the heap after each pattern.
#[test]
fn a_packed_row_after_another_form_allocates_only_its_own_parts() {
    for pattern in [[3, 0, 1], [5, 1, 0], [4, 1, 5], [3, 5, 3], [3, 4, 3]] {
        let baseline = live();
        let mut grid = grid_at_history_capacity(pattern);
        let rows = 3_000;
        let storage = grid.row_storage_allocs();
        let mut fills = Vec::new();
        let events = measured_scrolls(&mut grid, pattern, rows, &mut fills);
        assert!(grid.row_storage_allocs() - storage <= rows as u64, "pattern {pattern:?}");
        let packed_rows = rows / 3 * pattern.iter().filter(|kind| **kind >= 3).count();
        assert!(events <= rows + 2 * packed_rows, "pattern {pattern:?}: {events} events");
        check_heap(&grid, baseline);
    }
}

/// With a fill carrying a hyperlink and a combining mark, row-storage events stay at most one per
/// row, and every other event is a fill clone: at most `cols` clones of the fill per row (the
/// written rows' first cells are plain, so compression clones nothing that allocates).
#[test]
fn an_attribute_bearing_fill_adds_only_its_own_clones() {
    let mut fill = Cell::default();
    fill.set_hyperlink(Some(HyperlinkId(9)));
    fill.set_extras(Some("\u{0301}".into()));
    for pattern in [[0usize, 0, 0], [1, 0, 2]] {
        let mut grid = grid_at_history_capacity(pattern);
        let cols = usize::from(grid.cols);
        let rows = 600;
        // One clone of the fill per scroll is handed in; clone them before measuring.
        let mut fills: Vec<Cell> = (0..rows).map(|_| fill.clone()).collect();
        let before = alloc_events();
        let probe = fill.clone();
        let per_fill_clone = alloc_events() - before;
        drop(probe);
        assert!(per_fill_clone >= 1, "precondition: cloning the fill must allocate");

        let storage_before = grid.row_storage_allocs();
        let events = measured_scrolls(&mut grid, pattern, rows, &mut fills);
        let storage_events = (grid.row_storage_allocs() - storage_before) as usize;
        assert!(
            storage_events <= rows,
            "pattern {pattern:?}: {storage_events} row buffers for {rows} rows"
        );
        let clone_events = events.saturating_sub(storage_events);
        assert!(
            clone_events <= rows * cols * per_fill_clone,
            "pattern {pattern:?}: {clone_events} attribute events exceed {rows} x {cols} fill clones"
        );
    }
}

/// Warm the deque before measuring. Whether a rich flat row earns runs or stays trimmed,
/// eject must move its representatives without a trial buffer or any rare-attribute clones.
#[test]
fn cold_history_eject_allocates_only_the_final_row_buffer() {
    let baseline = live();
    let mut grid = Grid::new(80, 1);
    grid.set_scrollback_limit(2);
    grid.scroll_up(1);
    // The full-width span is uniformly rich. The blank scroll fill needs none of those
    // payloads, so only the single cluster buffer may allocate.
    // The first evicted row with rare attributes also makes the pool that keeps their boxes.
    for (round, span) in [1, 1, 1, 1, 10, 20, 40, 80].into_iter().enumerate() {
        let row = grid.row_mut(0);
        for (column, cell) in row.iter_mut().enumerate() {
            if column < 40 || span == 80 {
                cell.ch = 'x';
                cell.set_hyperlink(Some(HyperlinkId(1 + (column / span % 2) as u64)));
                cell.set_extras(Some("\u{0301}".into()));
            } else {
                cell.set_hyperlink(Some(HyperlinkId(3)));
            }
        }
        assert!(row.storage().is_flat());
        let original = row.clone();
        let stamp = grid.row_content_seq_at_abs(grid.scrollback_len() as u64).unwrap();
        let storage = grid.row_storage_allocs();
        let before = alloc_events();
        grid.scroll_up(1);
        assert_eq!(alloc_events() - before, 1 + usize::from(round == 2), "span {span}");
        assert_eq!(grid.row_storage_allocs() - storage, 1);
        let reads = alloc_events();
        let stored = grid.scrollback_row(1).unwrap();
        assert_eq!(stored, &original);
        assert!(stored.get_range(19, 42).eq(original.get_range(19, 42)));
        assert_eq!(grid.row_content_seq_at_abs(1), Some(stamp));
        if span == 80 {
            assert_eq!(stored.len(), 80);
            assert_eq!(stored[79].hyperlink(), Some(HyperlinkId(1)));
            assert_eq!(stored[79].extras(), Some("\u{0301}"));
            assert!(stored.iter().all(|cell| cell == &stored[0]));
        } else {
            assert_eq!(stored[79].hyperlink(), Some(HyperlinkId(3)));
        }
        assert!(grid.row(0).iter().all(|cell| *cell == Cell::default()));
        assert_eq!(alloc_events(), reads);
        drop(original);
        check_heap(&grid, baseline);
        assert_eq!(stored.is_trimmed(), span <= 10, "span {span}");
        assert_eq!(stored.is_clustered(), span >= 20, "span {span}");
    }
    drop(grid);
    assert_eq!(live(), baseline);
}

/// A cell with its own link and marks in a string outside its box.
fn rich(mut cell: Cell, index: usize) -> Cell {
    cell.set_hyperlink(Some(HyperlinkId(index as u64 + 1)));
    cell.set_extras(Some("\u{301}".repeat(12).into_boxed_str()));
    cell
}

/// A name for messages, the row's cells, and the test for the form it is stored in.
type RichRow = (&'static str, Vec<Cell>, fn(&Line) -> bool);

/// Rows of `width` columns full of rare attributes, one for each form an ejected row can take, with
/// the test for that form.
fn rich_rows(width: usize) -> [RichRow; 6] {
    let row = |cells: Vec<Cell>, fill: Cell| {
        let mut cells = cells;
        cells.resize(width, fill);
        cells
    };
    let start = |count: usize, cell: fn(char) -> Cell| {
        (0..count).map(|index| rich(cell('r'), index)).collect::<Vec<_>>()
    };
    let text = |count: usize, styled: usize| {
        let mut cells: Vec<_> =
            (0..count).map(|index| plain((b'a' + index as u8 % 26) as char)).collect();
        for (index, cell) in cells[1..].iter_mut().take(styled).enumerate() {
            *cell = rich(plain('s'), index);
        }
        cells
    };
    [
        ("flat", row(start(width, tinted), Cell::default()), |line| line.storage().is_flat()),
        ("runs", row(Vec::new(), rich(tinted('='), 1)), Line::is_clustered),
        ("trimmed", row(start(9, tinted), Cell::default()), Line::is_trimmed),
        ("packed text", row(text(60, 0), Cell::default()), is_packed),
        ("packed with a palette", row(text(60, 30), Cell::default()), is_packed),
        ("packed and long", row(text(width - 1, 3), Cell::default()), is_packed),
    ]
}

/// At full history every arriving form meets every evicted one, free or still read by a view. The
/// arriving row reads back, the blank row is clean, a view keeps the row it shares, and the ledger
/// equals the heap, so no evicted payload survives in a reused buffer or leaks with it.
#[test]
fn every_arriving_form_replaces_every_evicted_one_without_a_stale_payload() {
    let width = 200;
    for pinned in [false, true] {
        for (evicted_name, evicted, evicted_form) in rich_rows(width) {
            for (arriving_name, arriving, arriving_form) in rich_rows(width) {
                let context = format!("{arriving_name} after {evicted_name}, pinned {pinned}");
                let baseline = live();
                let mut grid = Grid::new(width as u16, 1);
                grid.set_scrollback_limit(1);
                for (cell, source) in grid.row_mut(0).iter_mut().zip(&evicted) {
                    cell.clone_from(source);
                }
                grid.scroll_up(1);
                assert!(evicted_form(grid.scrollback_row(0).unwrap()), "{context}");
                check_heap(&grid, baseline);
                let view = pinned.then(|| grid.freeze_view(Some(0)));
                for (cell, source) in grid.row_mut(0).iter_mut().zip(&arriving) {
                    cell.clone_from(source);
                }
                // The view shows history alone, so the arriving row itself is free to be stored compactly.
                grid.scroll_up(1);
                assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (1, 1));
                let stored = grid.scrollback_row(0).unwrap();
                assert!(arriving_form(stored), "{context}");
                assert!(stored.iter().eq(&arriving), "{context}");
                assert!(grid.row(0).storage().is_flat() && grid.row(0).len() == width);
                assert!(grid.row(0).iter().all(|cell| *cell == Cell::default()), "{context}");
                check_heap(&grid, baseline);
                if let Some(view) = view {
                    assert!(view.row_at_abs(0).unwrap().iter().eq(&evicted), "{context}");
                    drop(view);
                    check_heap(&grid, baseline);
                }
                drop(grid);
                assert_eq!(live(), baseline, "{context}: residual allocation");
            }
        }
    }
}

/// Random output, edits, pins, evictions and resizes leave both grids charged exactly what they
/// hold, and dropping them returns every byte. A row that wrongly believed its cells own nothing
/// would leak them here. A style or a marked letter that keeps coming back gets cells that all rows share
/// and no grid is charged for, so exactly those bytes may be left, and never fewer than before.
#[test]
fn random_output_is_charged_and_released_to_the_byte() {
    let shared_at_start = shared_table_bytes();
    let mut shared = 0;
    let mut check = |uncharged: isize, context: &str| {
        // Another test's thread can add to the tables too, but not to what this thread allocated.
        let most = (shared_table_bytes() - shared_at_start) as isize;
        assert!((shared..=most).contains(&uncharged), "{context}: {uncharged} of {most}");
        shared = uncharged;
    };
    let start = live();
    for seed in 1..=24u64 {
        let mut pair = GridPair::new(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        for step in 0..400 {
            pair.step();
            let bytes = charged(&pair.fast) + charged(&pair.scalar) + pair.list_bytes();
            check(live() - start - bytes as isize, &format!("seed {seed} step {step}"));
        }
        pair.assert_equal(true, &format!("seed {seed}"));
        pair.release_views();
        let bytes = charged(&pair.fast) + charged(&pair.scalar);
        check(live() - start - bytes as isize, &format!("seed {seed}: views released"));
        drop(pair);
        check(live() - start, &format!("seed {seed}: residual allocation"));
    }
}

/// Tab stops that a program sets or clears cost the grid a table of its own, on whichever screen is shown.
/// It is charged while it exists and given back with a reset.
#[test]
fn custom_tab_stops_are_charged_until_they_are_reset() {
    let baseline = live();
    let mut grid = Grid::new(20, 3);
    let plain = charged(&grid);
    grid.clear_tab_stops();
    assert!(charged(&grid) > plain);
    check_heap(&grid, baseline);
    grid.enter_alt_screen();
    grid.set_tab_stop(true);
    check_heap(&grid, baseline);
    grid.leave_alt_screen();
    grid.reset_tab_stops();
    assert_eq!(charged(&grid), plain);
    check_heap(&grid, baseline);
}

/// A full wide screen makes half a million rows of one column, of which the screen and history keep a
/// few thousand. The rest never wait in memory together.
#[test]
fn a_very_narrow_resize_never_holds_every_row() {
    let mut grid = Grid::new(4096, 128);
    for row in 0..128 {
        for column in 0..4096_u32 {
            grid.row_mut(row)[column as usize] = plain(char::from(b'a' + (column % 26) as u8));
        }
    }
    grid.goto(127, 4095);
    let start = live();
    PEAK.set(start);
    grid.resize(1, 128);
    assert_eq!(grid.scrollback_len(), 1_000);
    // The old screen is let go row by row, so the new rows need little room beside it.
    let grown = PEAK.get() - start;
    assert!(grown < 1 << 20, "{grown} bytes");
}

/// Rows of history that fit a much wider screen grow with it. Each is stored compactly before the next
/// one is read, also one too short or too varied to be stored as codes, so none of them costs its width.
#[test]
fn history_rows_that_grow_never_wait_as_cells() {
    // More kinds of cells than one palette holds.
    let varied: Vec<_> = (0..300_u32)
        .map(|index| {
            let color = Color::Rgb(index as u8, (index >> 8) as u8, 9);
            Cell::plain('x', color, Color::Default, CellFlags::empty())
        })
        .collect();
    let short = vec![plain('a'), plain('b')];
    for (cells, rows) in [(short, 1_500), (varied, 400)] {
        let mut grid = Grid::new(cells.len() as u16, 4);
        grid.set_scrollback_limit(rows);
        for _ in 0..rows {
            grid.row_mut(3).as_flat_slice_mut().clone_from_slice(&cells);
            grid.scroll_up(1);
        }
        grid.goto(3, 0);
        let start = live();
        PEAK.set(start);
        grid.resize(4096, 4);
        let grown = PEAK.get() - start;
        assert!(grown < 1 << 20, "{} columns: {grown} bytes", cells.len());
        assert_eq!((grid.scrollback_len(), grid.budget_trimmed_rows()), (rows, 0));
        assert_eq!(grid.scrollback_row(rows - 1).unwrap()[1], cells[1]);
    }
}

/// Blank rows above the cursor cannot stay on a lower screen, so they are not kept until it is reached.
#[test]
fn blank_rows_above_the_cursor_do_not_wait() {
    let mut grid = Grid::new(2, 4096);
    grid.goto(4095, 0);
    let start = live();
    PEAK.set(start);
    grid.resize(4096, 16);
    // The new screen has 16 rows of cells. A few more are held while rows move.
    let grown = PEAK.get() - start;
    let row_bytes = 4096 * size_of::<Cell>() as isize;
    assert!(grown < 24 * row_bytes, "{} rows", grown / row_bytes);
}
