//! Does the grid stay inside its budget, measured against real heap?
//!
//! Every accounting defect in this milestone shared one shape: a figure
//! checked against the number it was derived from rather than against memory
//! actually held. A counting allocator is the check that catches all of them,
//! and it has to live in an integration test because `#[global_allocator]` is
//! crate-wide.

#![warn(clippy::min_ident_chars)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell as CountCell;
use std::sync::atomic::{AtomicUsize, Ordering};

use sonicterm_grid::grid::{Cell, CellFlags, Color, Grid, MAX_GRID_CELLS};
use sonicterm_grid::hyperlink::HyperlinkId;

static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// Allocation events on this thread: every `alloc` and every `realloc`.
    ///
    /// Per thread, because the harness's own threads (result reporting, a finished test's
    /// teardown) allocate while a test measures, and the `MEASURE` lock cannot serialize them.
    /// A const-initialized `Cell` has no destructor, so reaching it never allocates or re-enters.
    static ALLOC_EVENTS: CountCell<usize> = const { CountCell::new(0) };
    // Exact signed deltas for fixtures that allocate and free entirely on this thread.
    static LOCAL_BYTES: CountCell<isize> = const { CountCell::new(0) };
}

/// Count one allocation event on the calling thread; a thread already tearing down its locals is skipped.
fn note_alloc_event() {
    let _ = ALLOC_EVENTS.try_with(|events| events.set(events.get() + 1));
}

struct Counting;

// SAFETY: Operations forward exact pointers, layouts, and sizes to `System`; atomic and const thread-local counts allocate nothing and cannot re-enter.
unsafe impl GlobalAlloc for Counting {
    // SAFETY: `layout` must be valid; the byte and event counts are allocation-free before forwarding it unchanged.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        let _ = LOCAL_BYTES.try_with(|bytes| bytes.set(bytes.get() + layout.size() as isize));
        note_alloc_event();
        // SAFETY: `layout` is the exact valid layout received under `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }
    // SAFETY: `ptr` and its original `layout` must match; allocation-free bookkeeping cannot re-enter deallocation.
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        let _ = LOCAL_BYTES.try_with(|bytes| bytes.set(bytes.get() - layout.size() as isize));
        // SAFETY: `ptr` and original `layout` are forwarded unchanged from the valid deallocation call.
        unsafe { System.dealloc(ptr, layout) }
    }
    // SAFETY: `ptr`, original `layout`, and `new_size` must be valid; the byte and event counts allocate nothing and cannot re-enter.
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE_BYTES.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        LIVE_BYTES.fetch_sub(layout.size().saturating_sub(new_size), Ordering::Relaxed);
        let _ = LOCAL_BYTES.try_with(|bytes| {
            bytes.set(bytes.get() + new_size as isize - layout.size() as isize);
        });
        note_alloc_event();
        // SAFETY: `ptr`, original `layout`, and `new_size` are forwarded unchanged under `GlobalAlloc::realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Serialises the tests, because the allocator is process-global.
///
/// Concurrent tests attribute each other's allocations to whichever one is
/// reading. A lock rather than `--test-threads=1`: a suite that only works
/// under a flag will eventually run without it.
static MEASURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn held() -> usize {
    LIVE_BYTES.load(Ordering::Relaxed)
}

/// Allocation events the calling thread has made so far.
fn alloc_events() -> usize {
    ALLOC_EVENTS.with(CountCell::get)
}

fn budget() -> usize {
    MAX_GRID_CELLS as usize * std::mem::size_of::<Cell>()
}

/// Fill a grid by scrolling, the way `cat` does. No resize.
fn fill_by_scrolling(cols: u16, rows: u32, linked: bool) -> Grid {
    scroll_text(cols, rows, linked, false)
}

/// Alternating columns prevent long runs from hiding byte-budget pressure at wide widths.
fn scroll_text(cols: u16, rows: u32, linked: bool, alternate: bool) -> Grid {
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
                let letter = if alternate && column % 2 == 1 { 'y' } else { 'x' };
                grid.put_char(letter, Color::Default, Color::Default, CellFlags::empty());
            }
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid
}

/// Fill a grid with text carrying grapheme extras, the way accented or ZWJ
/// emoji output does.
///
/// Each lead character is followed by `marks` zero-width combining marks. Those
/// do not advance the cursor; they are appended to the lead cell's extras
/// string, one heap allocation per cell that the cell's own size does not
/// describe.
fn fill_with_extras(cols: u16, rows: u32, marks: usize) -> Grid {
    let mut grid = Grid::new(cols, 24);
    grid.set_scrollback_limit(usize::MAX);
    for _ in 0..rows {
        for _ in 0..cols {
            grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
            for _ in 0..marks {
                // U+0301 COMBINING ACUTE ACCENT: zero width, 2 bytes UTF-8.
                grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
            }
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid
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

/// Repeated plain text must fill the same wide history without spending half the byte
/// budget. Check exact heap truth so under-reporting or discarding rows cannot pass.
#[test]
fn cold_history_eject_repeated_text_reaches_the_row_limit_without_budget_eviction() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let before = LOCAL_BYTES.with(CountCell::get);
    let grid = fill_by_scrolling(200, 200_000, false);
    let truth = LOCAL_BYTES.with(CountCell::get) - before;
    assert_eq!(grid.scrollback_len(), MAX_GRID_CELLS as usize / 200 - 24);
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
/// `FatAttributes::extras` is an `Option<Box<str>>` holding a cell's trailing
/// zero-width codepoints. `size_of::<FatAttributes>()` describes the pointer
/// and not the string behind it, so a figure built from it alone would report
/// a grid of accented text the same as a grid of plain linked cells.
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
fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// Rewrite the bottom visible row in place as one of three eject shapes: 0 uniform (compresses),
/// 1 thirty letters then blanks (trims), 2 a letter in every column (stays flat). Writing plain
/// cells over plain cells allocates nothing.
fn write_bottom_row_kind(grid: &mut Grid, kind: usize) {
    let cols = usize::from(grid.cols);
    let bottom = grid.rows - 1;
    let row = grid.row_mut(bottom);
    match kind {
        0 => row.fill_range(0, cols, plain('=')),
        1 => {
            for column in 0..30 {
                row.set(column, plain(char::from(b'a' + (column % 26) as u8)));
            }
            row.fill_range(30, cols, Cell::default());
        }
        _ => {
            for column in 0..cols {
                row.set(column, plain(char::from(b'a' + (column % 26) as u8)));
            }
        }
    }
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
/// rebuilt from its cells. Before, each scroll allocated the one-cluster vector and rebuilt the
/// recycled oldest row, about two per row.
#[test]
fn a_uniform_stream_at_capacity_allocates_at_most_once_per_row() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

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
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let mut grid = grid_at_history_capacity([1, 0, 2]);
    let rows = 3_000;
    let mut fills = Vec::new();
    let events = measured_scrolls(&mut grid, [1, 0, 2], rows, &mut fills);
    assert!(events <= rows, "{events} allocation events for {rows} scrolled mixed rows");
}

/// With a fill carrying a hyperlink and a combining mark, row-storage events stay at most one per
/// row, and every other event is a fill clone: at most `cols` clones of the fill per row (the
/// written rows' first cells are plain, so compression clones nothing that allocates).
#[test]
fn an_attribute_bearing_fill_adds_only_its_own_clones() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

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

/// Warm the deque before measuring. Whether a rich flat row earns runs or stays trimmed,
/// eject must move its representatives without a trial buffer or any rare-attribute clones.
#[test]
fn cold_history_eject_allocates_only_the_final_row_buffer() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let baseline = LOCAL_BYTES.with(CountCell::get);
    let mut grid = Grid::new(80, 1);
    grid.set_scrollback_limit(2);
    grid.scroll_up(1);
    // The full-width span is uniformly rich. The blank scroll fill needs none of those
    // payloads, so only the single cluster buffer may allocate.
    for span in [1, 10, 20, 40, 80] {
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
        assert_eq!(alloc_events() - before, 1, "span {span}");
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
        check_view_heap(&grid, baseline);
        assert_eq!(stored.is_trimmed(), span <= 10, "span {span}");
        assert_eq!(stored.is_clustered(), span >= 20, "span {span}");
    }
    drop(grid);
    assert_eq!(LOCAL_BYTES.with(CountCell::get), baseline);
}

/// Trimmed history is charged what it holds: after short rows fill history, its reported figure
/// tracks the real heap, and history retains at most half its flat figure.
#[test]
fn trimmed_history_is_charged_what_it_holds() {
    let _serialised = MEASURE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    let before = held();
    let mut grid = Grid::new(200, 24);
    grid.set_scrollback_limit(usize::MAX);
    for line_index in 0..3_000usize {
        for column in 0..20 {
            let letter = char::from(b'a' + ((line_index + column) % 26) as u8);
            grid.put_char(letter, Color::Default, Color::Default, CellFlags::empty());
        }
        grid.carriage_return();
        grid.linefeed();
    }
    let truth = held().saturating_sub(before);
    let reported = grid.retained_amount().bytes;

    let history = grid.retained_amount_by_region().history;
    assert!(grid.scrollback_trimmed_rows() >= 2_900, "precondition: history must be trimmed");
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

/// No other test thread's allocations can mask a missing header, rare box or slot vector.
fn check_view_heap(grid: &Grid, baseline: isize) {
    let owned = grid.retained_amount();
    assert_eq!(owned, grid.retained_amount_by_region().total());
    let extra = grid.view_retention().retained_amount();
    assert_eq!(extra.items, 0);
    assert_eq!(LOCAL_BYTES.with(CountCell::get) - baseline, (owned.bytes + extra.bytes) as isize);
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
    let baseline = LOCAL_BYTES.with(CountCell::get);
    let mut grid = Grid::new(80, 3);
    grid.row_mut(1)[0].set_hyperlink(Some(HyperlinkId(9)));
    grid.scroll_up(2);
    let expected = grid.view_allocation_bytes(Some(0));
    let before = LOCAL_BYTES.with(CountCell::get);
    let primary = grid.freeze_view(Some(0));
    assert_eq!(LOCAL_BYTES.with(CountCell::get) - before, expected as isize);
    assert!(primary.row_at_abs(0).unwrap().is_clustered());
    assert!(primary.row_at_abs(1).unwrap().is_trimmed());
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
    let held = || LOCAL_BYTES.with(CountCell::get);
    let baseline = held();
    let mut grid = Grid::new(80, 3);
    let receipt = grid.view_retention();
    let empty = receipt.retained_amount();
    grid.row_mut(1)[0].set_hyperlink(Some(HyperlinkId(9)));
    grid.row_mut(2)[0].set_extras(Some("\u{0301}".into()));
    grid.scroll_up(2);
    let view = grid.freeze_view(Some(0));
    for row in 0..3 {
        assert!(std::ptr::eq(grid.row_at_abs(row).unwrap(), view.row_at_abs(row).unwrap()));
    }
    check_view_heap(&grid, baseline);
    drop(grid);
    let extra = receipt.retained_amount();
    assert_eq!(extra.items, 0);
    assert_eq!(held() - baseline, extra.bytes as isize);
    assert!(view.row_at_abs(0).unwrap().is_clustered());
    assert!(view.row_at_abs(1).unwrap().is_trimmed());
    assert_eq!(view.row_at_abs(1).unwrap()[0].hyperlink(), Some(HyperlinkId(9)));
    assert_eq!(view.row_at_abs(2).unwrap()[0].extras(), Some("\u{0301}"));
    drop(view);
    assert_eq!(receipt.retained_amount(), empty);
    assert_eq!(held() - baseline, empty.bytes as isize);
    drop(receipt);
    assert_eq!(held(), baseline);
}

/// A distinct last column keeps each linked row flat, forcing the byte ceiling ahead of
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
            let mut linked = plain('x');
            linked.set_hyperlink(Some(HyperlinkId(7)));
            grid.row_mut(0).fill_range(0, 511, linked);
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
