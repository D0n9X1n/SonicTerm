//! Does the grid stay inside its budget, measured against real heap?
//!
//! Every accounting defect in this milestone shared one shape: a figure
//! checked against the number it was derived from rather than against memory
//! actually held. A counting allocator is the check that catches all of them,
//! and it has to live in an integration test because `#[global_allocator]` is
//! crate-wide.

#![warn(clippy::min_ident_chars)]

use std::cell::Cell as CountCell;
use std::sync::atomic::Ordering;

use sonicterm_grid::grid::{Cell, CellFlags, Color, Grid, GridView, MAX_GRID_CELLS};
use sonicterm_grid::hyperlink::HyperlinkId;
use sonicterm_grid::line::{Line, LineStorage};

#[path = "support/heap_counter.rs"]
mod heap_counter;
use heap_counter::{alloc_events, LIVE_BYTES, LOCAL_BYTES};
#[path = "support/history_rows.rs"]
mod history_rows;

/// Serialises the tests, because the allocator is process-global.
///
/// Concurrent tests attribute each other's allocations to whichever one is
/// reading. A lock rather than `--test-threads=1`: a suite that only works
/// under a flag will eventually run without it.
static MEASURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn held() -> usize {
    LIVE_BYTES.load(Ordering::Relaxed)
}

/// Whether `line` is stored as byte codes.
fn is_packed(line: &Line) -> bool {
    matches!(line.storage(), LineStorage::Packed { .. })
}

fn budget() -> usize {
    MAX_GRID_CELLS as usize * std::mem::size_of::<Cell>()
}

/// Fill a grid by scrolling, the way `cat` does. No resize.
fn fill_by_scrolling(cols: u16, rows: u32, linked: bool) -> Grid {
    scroll_text(cols, rows, linked, false)
}

/// `unpackable` rows hold a different letter in every column, so byte codes save nothing, they stay
/// flat, and no compact form hides byte-budget pressure at wide widths.
fn scroll_text(cols: u16, rows: u32, linked: bool, unpackable: bool) -> Grid {
    let mut grid = Grid::new(cols, 24);
    // A user config sets this directly: `scrollback` is a plain `usize` in
    // TOML, passed to `set_scrollback_limit` unchanged.
    grid.set_scrollback_limit(usize::MAX);
    for row in 0..rows {
        for column in 0..cols {
            if linked {
                grid.put_char_linked(
                    'x',
                    Color::Default,
                    Color::Default,
                    CellFlags::empty(),
                    Some(HyperlinkId(u64::from(row) + 1)),
                );
            } else {
                let letter = if unpackable { distinct_letter(column) } else { 'x' };
                grid.put_char(letter, Color::Default, Color::Default, CellFlags::empty());
            }
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid
}

#[path = "support/history_corpus.rs"]
mod history_corpus;
use history_corpus::fill_with_extras;

/// A transient allocation must raise the peak even if nothing survives the sample.
#[test]
fn history_corpus_peak_sees_released_scratch() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    history_corpus::check_peak();
}

/// Compare the same deep history in flat, prefix-trimmed and production storage.
#[test]
fn history_corpus_equal_rows_and_allocator_totals() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    history_corpus::compare();
}

/// Ordinary output must not grow the grid past its budget.
///
/// Enforcement must run as rows scroll into history, not only on alt-screen
/// transitions and resize: a grid growing through `cat` sees neither. The
/// fill here has no resize anywhere in the sequence and must still stay in
/// budget, with and without linked cells.
#[test]
fn scrolling_alone_keeps_the_grid_inside_its_budget() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    for (cols, linked) in [(1u16, true), (1, false), (80, true), (200, false)] {
        let before = held();
        // At 200 columns require a real budget trim, not merely enough compressed rows
        // to hit the row limit. The repeated-text case below uses the same number of writes.
        let grid = scroll_text(cols, 200_000, linked, cols == 200);
        if cols == 200 {
            assert!(grid.budget_trimmed_rows() > 0);
        }
        let truth = held().saturating_sub(before);
        let reported = grid.retained_amount().bytes;

        assert!(
            truth > budget() / 2,
            "cols={cols} linked={linked}: the fill must approach the budget or this \
             asserts nothing (held {truth})"
        );

        // The amortization window: the scroll path checks every
        // ROWS_BETWEEN_BUDGET_CHECKS scrolls, so the grid may overshoot by
        // that many rows before the next walk.
        let ceiling = budget() + budget() / 8;
        assert!(
            truth <= ceiling,
            "cols={cols} linked={linked}: real heap {truth} exceeds the budget {} by {} \
             — scrolling alone must bound the grid",
            budget(),
            truth.saturating_sub(budget())
        );

        // And the reported figure must not understate what is held, or the
        // budget is enforced against a number smaller than reality.
        assert!(
            reported + truth / 20 >= truth,
            "cols={cols} linked={linked}: reported {reported} understates real heap {truth}"
        );
        drop(grid);
    }
}

/// Wide rows of repeated plain text must all stay in history without spending half the byte
/// budget. Check exact heap truth so under-reporting or discarding rows cannot pass.
#[test]
fn cold_history_eject_keeps_all_rows_of_repeated_text_without_budget_eviction() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let before = LOCAL_BYTES.with(CountCell::get);
    let grid = fill_by_scrolling(200, 40_000, false);
    let truth = LOCAL_BYTES.with(CountCell::get) - before;
    // The filler's newline is a character too, so a line is one column longer than the screen.
    assert_eq!(grid.scrollback_len(), 40_000 * 201 / 200 - 24);
    assert_eq!(grid.budget_trimmed_rows(), 0);
    assert!(truth > 0 && (truth as usize) < budget() / 2, "held {truth}");
    assert!(grid.retained_amount().bytes + truth as usize / 20 >= truth as usize);
    check_view_heap(&grid, before);
}

/// The reported figure must track real heap, not a subset of it.
///
/// `retained_amount` counts cells, rare-attribute boxes, and row containers.
/// Enforcement used to compare only the first of the three.
#[test]
fn the_reported_figure_tracks_real_heap() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    for (cols, linked) in [(80u16, true), (80, false)] {
        let before = held();
        let grid = fill_by_scrolling(cols, 20_000, linked);
        let truth = held().saturating_sub(before);
        let reported = grid.retained_amount().bytes;

        assert!(truth > 0, "precondition: filling allocated");
        let ratio = truth as f64 / reported.max(1) as f64;
        assert!(
            (0.85..=1.15).contains(&ratio),
            "cols={cols} linked={linked}: reported {reported} against real heap {truth} \
             ({ratio:.2}x) — the figure the governor is charged must be the memory held"
        );
        drop(grid);
    }
}

/// A grid over budget must come back under it on resize too.
///
/// Resize is where enforcement always ran. It must still work, and it must
/// use the same figure the scroll path does.
#[test]
fn resize_brings_an_over_budget_grid_back_under() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let before = held();
    let mut grid = fill_by_scrolling(80, 50_000, true);
    grid.resize(81, 24);
    let truth = held().saturating_sub(before);

    assert!(
        truth <= budget() + budget() / 8,
        "after resize, real heap {truth} exceeds the budget {}",
        budget()
    );
}

/// Trimming must not cost the user their visible screen.
///
/// Scrollback is the term that shrinks; the rows on screen are what the user
/// is looking at and must survive.
#[test]
fn trimming_preserves_the_visible_screen() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let mut grid = fill_by_scrolling(80, 100_000, true);
    grid.put_char('Z', Color::Default, Color::Default, CellFlags::empty());

    let row = grid.cursor.row;
    let text: String = grid.row(row).iter().map(|cell| cell.ch).collect();
    assert!(text.contains('Z'), "the most recent output must survive trimming");
    assert!(grid.retained_amount().items > 0, "the grid must still hold rows");
}

/// Enforcement must compare the figure it reports, not a subset of it.
///
/// Measured on a grid the scroll path has already trimmed: **cell bytes 9 MiB,
/// reported 25 MiB, budget 24 MiB.** `retained_cell_bytes()` says the grid is
/// comfortably inside its budget; `retained_amount()` — the figure the
/// governor is charged — says it is over. The two disagree by the boxes and
/// containers one counts and the other does not.
///
/// This is the state a resize lands in, which is why enforcement comparing the
/// smaller figure would decline to act on a grid that is genuinely over.
#[test]
fn enforcement_sees_the_same_figure_the_governor_is_charged() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let grid = fill_by_scrolling(80, 200_000, true);

    let cell_bytes: usize = grid
        .rows_iter()
        .chain(grid.scrollback_iter())
        .map(sonicterm_grid::line::Line::approx_capacity_byte_size)
        .sum();
    let reported = grid.retained_amount().bytes;

    assert!(
        reported > cell_bytes,
        "precondition: the two figures must differ, or this asserts nothing \
         (cells {cell_bytes}, reported {reported})"
    );

    // The gap must be material — boxes and containers are the whole point.
    assert!(
        reported > cell_bytes + cell_bytes / 2,
        "the excluded terms must be significant: cells {cell_bytes}, reported {reported}"
    );

    // And the reported figure is what real heap follows.
    assert!(
        reported >= cell_bytes,
        "reported {reported} must not understate cell storage {cell_bytes}"
    );
}

/// Grapheme extras must be counted, not assumed small.
///
/// `FatAttributes::extras` holds a cell's trailing zero-width codepoints: a
/// few inside the box, more in a string of their own that
/// `size_of::<FatAttributes>()` does not describe. A figure built from the box
/// alone would report a grid of heavily marked text the same as a grid of plain
/// linked cells. One mark covers the inline form, the larger counts the string.
///
/// With a full scrollback of combining marks the string payload is the larger
/// term, so leaving it out would understate real heap by about half.
///
/// Reached by ordinary output. Combining marks and ZWJ emoji both land here; no
/// resize, no configuration change, and no alternate screen is involved.
#[test]
fn grapheme_extras_are_counted_against_real_heap() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    for marks in [1usize, 8, 32] {
        let before = held();
        let grid = fill_with_extras(80, 4_000, marks);
        let truth = held().saturating_sub(before);
        let reported = grid.retained_amount().bytes;

        assert!(truth > 0, "precondition: filling must allocate");

        // Understating is the direction that matters: the governor is charged
        // the reported figure and the grid enforces its budget against it, so
        // an undercount both admits past the cap and declines to trim.
        assert!(
            reported + truth / 50 >= truth,
            "marks={marks}: reported {reported} understates real heap {truth} by {} ({:.2}x)",
            truth.saturating_sub(reported),
            truth as f64 / reported.max(1) as f64
        );
        assert!(
            reported <= truth + truth / 20 + 4096,
            "marks={marks}: reported {reported} overstates real heap {truth}"
        );
        drop(grid);
    }
}

/// A grid of extras-bearing text must stop at the budget, in real memory.
///
/// The case the ratio assertion above cannot make on its own: enforcement
/// compares `retained_amount()`, so a payload left uncounted would let the
/// grid judge itself compliant and keep accepting rows far past its budget.
/// Measuring the real heap catches that, where the reported figure alone
/// would read in band.
#[test]
fn extras_bearing_output_stops_at_the_budget() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let before = held();
    let grid = fill_with_extras(80, 60_000, 32);
    let truth = held().saturating_sub(before);

    assert!(
        truth > budget() / 2,
        "precondition: the fill must approach the budget or this asserts nothing (held {truth})"
    );

    // The same amortization window the plain-scrolling test allows: the scroll
    // path checks every ROWS_BETWEEN_BUDGET_CHECKS scrolls.
    let ceiling = budget() + budget() / 8;
    assert!(
        truth <= ceiling,
        "real heap {truth} exceeds the budget {} by {} — output carrying combining marks \
         must be bounded like any other",
        budget(),
        truth.saturating_sub(budget())
    );
    drop(grid);
}

/// Allowance for allocations the test harness itself makes inside a
/// measurement window.
///
/// [`MEASURE`] serialises this file's measurement code, but the harness runs
/// its own per-test bookkeeping on sibling threads that are blocked on the
/// lock, and those allocations still land in whichever window is open.
/// Measured at up to 5,716 bytes in a nine-test parallel run, against zero
/// when the same measurement runs alone.
///
/// So an exact equality here would be asserting on the harness, not the grid.
/// Terms smaller than this floor are pinned in unit tests instead, where no
/// allocator is involved and the figure can be checked exactly.
const HARNESS_NOISE_BYTES: usize = 64 * 1024;

/// While an alternate screen is active, both screens must be counted.
///
/// The saved primary is a whole `Box<Grid>`: deque spines, its own dirty
/// bitset, its prompt ring, and the struct itself.
///
/// This measures the proportional question — is the saved primary counted at
/// all, or does entering an alternate screen make 25 MB of history vanish from
/// the figure while it stays in memory. The fixed-size container term is below
/// the noise floor here and is pinned exactly in a unit test.
#[test]
fn an_active_alternate_screen_counts_both_screens() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let before = held();
    let mut grid = fill_by_scrolling(80, 5_000, true);
    let primary_reported = grid.retained_amount().bytes;

    grid.enter_alt_screen();
    let truth = held().saturating_sub(before);
    let reported = grid.retained_amount().bytes;

    assert!(
        primary_reported > budget() / 8,
        "precondition: the saved primary must be substantial (held {primary_reported})"
    );
    assert!(
        reported + HARNESS_NOISE_BYTES >= truth,
        "alt active: reported {reported} understates real heap {truth} by {} — the saved \
         primary is memory held while the alternate screen shows",
        truth.saturating_sub(reported)
    );

    // The saved primary must be visible in the figure, not silently dropped.
    let regions = grid.retained_amount_by_region();
    assert!(
        regions.alternate.bytes > budget() / 8,
        "the saved primary must be charged while the alternate screen is active \
         (alternate {})",
        regions.alternate.bytes
    );
    assert_eq!(
        regions.total().bytes,
        reported,
        "the three regions must sum to the total the governor is charged"
    );

    // Writing into the alternate screen must stay counted too.
    for _ in 0..200 {
        for _ in 0..80 {
            grid.put_char('y', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    let truth = held().saturating_sub(before);
    assert!(
        grid.retained_amount().bytes + HARNESS_NOISE_BYTES >= truth,
        "after writing to the alternate screen, reported {} understates real heap {truth}",
        grid.retained_amount().bytes
    );

    grid.leave_alt_screen();
    let truth = held().saturating_sub(before);
    assert!(
        grid.retained_amount().bytes + HARNESS_NOISE_BYTES >= truth,
        "after leaving, reported {} understates real heap {truth}",
        grid.retained_amount().bytes
    );
    drop(grid);
}

/// Trimming history must return memory, not just reduce the figure.
///
/// A reported drop with no matching heap drop is the defect this measures for:
/// it would mean rows were forgotten while their capacity stayed held, and the
/// governor would be told memory came back that never did.
#[test]
fn shrinking_the_scrollback_limit_returns_real_memory() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let before = held();
    let mut grid = fill_by_scrolling(80, 20_000, true);
    let truth_before = held().saturating_sub(before);
    let reported_before = grid.retained_amount().bytes;

    assert!(
        truth_before > budget() / 2,
        "precondition: the grid must hold enough for trimming to be visible ({truth_before})"
    );

    grid.set_scrollback_limit(100);
    let truth_after = held().saturating_sub(before);
    let reported_after = grid.retained_amount().bytes;

    let reported_drop = reported_before.saturating_sub(reported_after);
    let truth_drop = truth_before.saturating_sub(truth_after);

    assert!(
        reported_drop > reported_before / 2,
        "precondition: the reported figure must fall materially (dropped {reported_drop})"
    );

    // The heap must follow the figure down. Allowing the reported drop to
    // exceed the real one by a twentieth covers container slack that is
    // legitimately retained.
    assert!(
        truth_drop + reported_drop / 20 >= reported_drop,
        "reported fell by {reported_drop} but real heap only fell by {truth_drop} — \
         a reported drop with no memory returned is capacity retained, not released"
    );
    assert!(
        reported_after + HARNESS_NOISE_BYTES >= truth_after,
        "after trimming, reported {reported_after} understates real heap {truth_after}"
    );
    drop(grid);
}

/// A plain cell holding `character`.
/// A one-column letter no other column has.
fn distinct_letter(column: u16) -> char {
    char::from_u32(0x100 + u32::from(column % 0x200)).expect("Latin letters")
}

fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// A colored cell. A row that starts or ends with one never packs as it leaves the screen.
fn tinted(character: char) -> Cell {
    Cell::plain(character, Color::Rgb(1, 2, 3), Color::Default, CellFlags::empty())
}

/// Trimming moves cells: a row whose prefix holds 40 hyperlinked cells is trimmed with exactly one
/// allocation (its new buffer) and no attribute clone, and reads back unchanged.
#[test]
fn trimming_moves_hyperlinked_cells_without_cloning_them() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let mut cells: Vec<Cell> = (0..40)
        .map(|column| {
            let mut cell = plain(char::from(b'a' + (column % 26) as u8));
            cell.set_hyperlink(Some(HyperlinkId(7)));
            cell
        })
        .collect();
    cells.resize(200, Cell::default());
    let original = sonicterm_grid::line::Line::from_flat(cells.clone());
    let mut line = sonicterm_grid::line::Line::from_flat(cells);

    let before = alloc_events();
    let released = line.try_trim();
    let events = alloc_events() - before;

    assert!(released.is_some() && line.is_trimmed());
    assert_eq!(events, 1, "trimming must allocate only its new buffer");
    assert_eq!(line, original);
    drop(released);
}

/// Compact history is charged what it holds: after short rows fill history, packed or as codes, its
/// reported figure tracks the real heap, and history retains at most half its flat figure.
#[test]
fn trimmed_history_is_charged_what_it_holds() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for color in [Color::Rgb(1, 2, 3), Color::Default, Color::Indexed(2)] {
        check_short_history(color);
    }
}

fn check_short_history(color: Color) {
    if matches!(color, Color::Rgb(..)) {
        history_rows::share_style(&Cell::plain('x', color, Color::Default, CellFlags::empty()));
    }
    let before = held();
    let exact = LOCAL_BYTES.with(CountCell::get);
    let mut grid = Grid::new(200, 24);
    grid.set_scrollback_limit(usize::MAX);
    for line_index in 0..3_000usize {
        for column in 0..20 {
            let letter = char::from(b'a' + ((line_index + column) % 26) as u8);
            grid.put_char(letter, color, Color::Default, CellFlags::empty());
        }
        grid.carriage_return();
        grid.linefeed();
    }
    let truth = held().saturating_sub(before);
    let reported = grid.retained_amount().bytes;

    let history = grid.retained_amount_by_region().history;
    let compact = |row: &&Line| match color {
        Color::Default => is_packed(row),
        Color::Indexed(_) | Color::Rgb(..) => matches!(row.storage(), LineStorage::Colored(_)),
    };
    let stored = grid.scrollback_iter().filter(compact).count();
    assert!(stored >= 2_900, "precondition: history must be compact in {color:?}");
    let flat_history = history.items * 200 * std::mem::size_of::<Cell>();
    assert!(
        history.bytes * 2 <= flat_history,
        "history retained {} bytes against a flat figure of {flat_history}",
        history.bytes
    );
    let ratio = truth as f64 / reported.max(1) as f64;
    assert!(
        (0.85..=1.15).contains(&ratio),
        "reported {reported} against real heap {truth} ({ratio:.2}x)"
    );
    check_view_heap(&grid, exact);
    drop(grid);
}

/// A first capture pays for one slot vector and one Arc header per displayed row, never the
/// linked cells. Later captures share the headers. A pinned eviction needs only a blank buffer.
#[test]
fn freezing_and_scrolling_never_clone_pinned_cell_payloads() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut grid = Grid::new(160, 4);
    grid.set_scrollback_limit(4);
    for row in 0..grid.rows {
        for cell in grid.row_mut(row) {
            cell.set_hyperlink(Some(HyperlinkId(7)));
        }
    }
    let before = alloc_events();
    let first = grid.freeze_view(None);
    assert_eq!(alloc_events() - before, 1 + usize::from(grid.rows));
    let before = alloc_events();
    let next = grid.freeze_view(None);
    assert_eq!(alloc_events() - before, 1);
    grid.scroll_up(4);
    let pinned = grid.freeze_view(None);
    let before = alloc_events();
    grid.scroll_up(4);
    assert_eq!(alloc_events() - before, 4);
    assert_eq!(first.row_at_abs(0).unwrap()[0].hyperlink(), Some(HyperlinkId(7)));
    assert_eq!(next.row_at_abs(0), first.row_at_abs(0));
    assert_eq!(pinned.row_at_abs(4), grid.scrollback_row(0));
}

/// Allocation counts are per thread: another thread allocating while a test measures adds nothing
/// to the measuring thread's count, so exact counts cannot pick up the harness's own allocations.
#[test]
fn allocation_events_ignore_other_threads() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let before = alloc_events();
    let other_thread_allocs = std::thread::spawn(|| {
        let boxes: Vec<Box<[u8; 64]>> = (0..100).map(|_| Box::new([0u8; 64])).collect();
        boxes.len()
    })
    .join()
    .expect("the allocating thread completes");
    let events = alloc_events() - before;

    assert_eq!(other_thread_allocs, 100);
    // Spawning and joining allocate a few events of their own on this thread (the handle and its
    // shared packet); the other thread's hundred boxes must not appear.
    assert!(events < 20, "{events} events counted on the measuring thread");
}

#[path = "support/grid_view_bound.rs"]
mod grid_view_bound;
use grid_view_bound::check_view_heap;

/// Both maximum-size generations stay charged exactly once across screen changes and release.
#[test]
fn view_bound_maximum_generations_match_the_allocator() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    grid_view_bound::maximum_generations();
}

/// Independent views share unchanged storage. Replacing a pinned row leaves its old payload
/// charged exactly once until the last reader lets go, whichever view finishes first.
#[test]
fn view_heap_tracks_overwrites_and_either_release_order() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for reverse in [false, true] {
        let baseline = LOCAL_BYTES.with(CountCell::get);
        let mut grid = Grid::new(80, 4);
        for row in 0..grid.rows {
            let cell = &mut grid.row_mut(row)[0];
            cell.set_hyperlink(Some(HyperlinkId(7)));
            cell.set_extras(Some("\u{0301}".into()));
        }
        check_view_heap(&grid, baseline);
        let first = grid.freeze_view(None);
        check_view_heap(&grid, baseline);
        grid.row_mut(0)[0] = Cell::default();
        let next = grid.freeze_view(None);
        check_view_heap(&grid, baseline);
        for row in 0..grid.rows {
            grid.row_mut(row)[0] = plain('y');
        }
        check_view_heap(&grid, baseline);
        assert_eq!(first.row_at_abs(0).unwrap()[0].extras(), Some("\u{0301}"));
        let (early, late) = if reverse { (next, first) } else { (first, next) };
        drop(early);
        check_view_heap(&grid, baseline);
        drop(late);
        check_view_heap(&grid, baseline);
        drop(grid);
        assert_eq!(LOCAL_BYTES.with(CountCell::get), baseline);
    }
}

/// Compact history may leave both screens before the consumer drops it. The independent
/// accounting handle must still describe every remaining allocation after Grid itself dies.
#[test]
fn view_heap_survives_eviction_resize_screen_swap_and_grid_drop() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for packs in [false, true] {
        check_view_heap_survives(packs);
    }
}

/// Eject a uniform row, then a short one starting with a linked cell. Colored rows become one run and
/// a trim; default ones pack, with the linked cell in the palette of enough text to pay for it.
fn eject_two_compact_rows(grid: &mut Grid, packs: bool) {
    if packs {
        grid.row_mut(1).fill_range(1, 20, plain('q'));
    } else {
        grid.row_mut(0).fill_range(0, 80, tinted(' '));
        grid.row_mut(1)[0] = tinted('q');
    }
    grid.row_mut(1)[0].set_hyperlink(Some(HyperlinkId(9)));
    grid.scroll_up(2);
}

fn assert_two_compact_rows(view: &GridView, packs: bool) {
    let (uniform, linked) = (view.row_at_abs(0).unwrap(), view.row_at_abs(1).unwrap());
    assert_eq!(is_packed(uniform) && is_packed(linked), packs);
    assert_eq!(uniform.is_clustered() && linked.is_trimmed(), !packs);
}

fn check_view_heap_survives(packs: bool) {
    let baseline = LOCAL_BYTES.with(CountCell::get);
    let mut grid = Grid::new(80, 3);
    eject_two_compact_rows(&mut grid, packs);
    let expected = grid.view_allocation_bytes(Some(0));
    let before = LOCAL_BYTES.with(CountCell::get);
    let primary = grid.freeze_view(Some(0));
    assert_eq!(LOCAL_BYTES.with(CountCell::get) - before, expected as isize);
    assert_two_compact_rows(&primary, packs);
    check_view_heap(&grid, baseline);
    grid.set_scrollback_limit(0);
    check_view_heap(&grid, baseline);
    grid.enter_alt_screen();
    let alternate = grid.freeze_view(None);
    check_view_heap(&grid, baseline);
    grid.resize(63, 2);
    check_view_heap(&grid, baseline);
    grid.leave_alt_screen();
    check_view_heap(&grid, baseline);
    let receipt = grid.view_retention();
    drop(grid);
    assert_eq!(
        LOCAL_BYTES.with(CountCell::get) - baseline,
        receipt.retained_amount().bytes as isize
    );
    drop(alternate);
    assert_eq!(
        LOCAL_BYTES.with(CountCell::get) - baseline,
        receipt.retained_amount().bytes as isize
    );
    assert_eq!(primary.row_at_abs(1).unwrap()[0].hyperlink(), Some(HyperlinkId(9)));
    drop(primary);
    assert_eq!(
        LOCAL_BYTES.with(CountCell::get) - baseline,
        receipt.retained_amount().bytes as isize
    );
    drop(receipt);
    assert_eq!(LOCAL_BYTES.with(CountCell::get), baseline);
}

/// No allocation on the unpinned ASCII path, including after the last frame lets go.
/// Replacing a pinned row repeatedly must never retain earlier generations.
#[test]
fn view_heap_churn_releases_each_generation() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let baseline = LOCAL_BYTES.with(CountCell::get);
    let mut grid = Grid::new(80, 4);
    let receipt = grid.view_retention();
    let empty = receipt.retained_amount();
    for _ in 0..128 {
        let before = alloc_events();
        grid.goto(0, 0);
        grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
        assert_eq!(alloc_events(), before);
        let held = grid.freeze_view(None);
        grid.row_mut(0)[0].ch = 'b';
        let replacement = grid.freeze_view(None);
        check_view_heap(&grid, baseline);
        assert_eq!(held.row_at_abs(0).unwrap()[0].ch, 'a');
        assert_eq!(replacement.row_at_abs(0).unwrap()[0].ch, 'b');
        drop((held, replacement));
        assert_eq!(receipt.retained_amount(), empty);
        check_view_heap(&grid, baseline);
    }
}

/// Destroy the grid while the viewport still points into its compact history and live screen.
/// Same-thread allocator deltas exclude concurrent test-runner bookkeeping down to the byte.
#[test]
fn view_heap_grid_drop_transfers_still_shared_backings() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for packs in [false, true] {
        check_grid_drop_transfers(packs);
    }
}

fn check_grid_drop_transfers(packs: bool) {
    let held = || LOCAL_BYTES.with(CountCell::get);
    let baseline = held();
    let mut grid = Grid::new(80, 3);
    let receipt = grid.view_retention();
    let empty = receipt.retained_amount();
    grid.row_mut(2)[0].set_extras(Some("\u{0301}".into()));
    eject_two_compact_rows(&mut grid, packs);
    let view = grid.freeze_view(Some(0));
    for row in 0..3 {
        assert!(std::ptr::eq(grid.row_at_abs(row).unwrap(), view.row_at_abs(row).unwrap()));
    }
    check_view_heap(&grid, baseline);
    drop(grid);
    let extra = receipt.retained_amount();
    assert_eq!(extra.items, 0);
    assert_eq!(held() - baseline, extra.bytes as isize);
    assert_two_compact_rows(&view, packs);
    assert_eq!(view.row_at_abs(1).unwrap()[0].hyperlink(), Some(HyperlinkId(9)));
    assert_eq!(view.row_at_abs(2).unwrap()[0].extras(), Some("\u{0301}"));
    drop(view);
    assert_eq!(receipt.retained_amount(), empty);
    assert_eq!(held() - baseline, empty.bytes as isize);
    drop(receipt);
    assert_eq!(held(), baseline);
}

/// A different letter in every column keeps each linked row flat, forcing the byte ceiling ahead of
/// the row limit. Re-pin the oldest history for each amortized budget check.
#[test]
fn view_heap_oldest_pins_stay_bounded_across_byte_trims() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let baseline = LOCAL_BYTES.with(CountCell::get);
    let mut grid = Grid::new(512, 8);
    grid.set_scrollback_limit(usize::MAX);
    let receipt = grid.view_retention();
    let empty = receipt.retained_amount();
    let fill_interval = |grid: &mut Grid| {
        for _ in 0..512 {
            for column in 0..512 {
                let mut linked = plain(distinct_letter(column));
                linked.set_hyperlink(Some(HyperlinkId(7)));
                let start = usize::from(column);
                grid.row_mut(0).fill_range(start, start + 1, linked);
            }
            grid.scroll_up(1);
        }
    };
    fill_interval(&mut grid);
    for _ in 0..3 {
        let trimmed = grid.budget_trimmed_rows();
        let evicted = grid.scrollback_evicted();
        let oldest = grid.freeze_view(Some(0));
        let pinned = receipt.retained_amount();
        fill_interval(&mut grid);
        let removed = grid.budget_trimmed_rows() - trimmed;
        assert!(removed >= u64::from(grid.rows));
        assert_eq!(grid.scrollback_evicted() - evicted, removed);
        assert!(grid.scrollback_len() > 0);
        assert!(receipt.retained_amount().bytes > pinned.bytes);
        assert_eq!(oldest.row_at_abs(0).unwrap()[0].hyperlink(), Some(HyperlinkId(7)));
        check_view_heap(&grid, baseline);
        assert!(grid.retained_amount().bytes + receipt.retained_amount().bytes <= budget());
        drop(oldest);
        assert_eq!(receipt.retained_amount(), empty);
        check_view_heap(&grid, baseline);
    }
    drop((grid, receipt));
    assert_eq!(LOCAL_BYTES.with(CountCell::get), baseline);
}

/// Actual allocation deltas distinguish a smaller pinned backing from moving its charge.
/// Compare identical streams with only the publication path changed. The narrow output
/// and longer numbered rows cover both sides of the display packing cutoff.
#[test]
fn stream_snapshot_heap_matches_ledger_and_never_increases_retention() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    grid_view_bound::stream_snapshot_heap();
}

/// A single direct expansion per edited packed line must cover every cell surgery path,
/// including clearing incoming wrap provenance on the cursor line during erase-above.
#[test]
fn stream_snapshot_packed_edits_match_flat_rows_without_temporary_copies() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    grid_view_bound::packed_edits();
}
