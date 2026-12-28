use super::*;
use crate::grid::grid_test_support::tinted;

/// Make compaction worthwhile with two identical flat rows, one in history and one live.
/// The hyperlink gives each row a rare-attribute box that must not be cloned to free slack.
fn linked_rows_with_spare_capacity() -> Grid {
    let mut grid = Grid::new(80, 2);
    for row in 0..2 {
        let mut cells =
            Vec::with_capacity(CAPACITY_EXCESS_FLOOR_BYTES / std::mem::size_of::<Cell>() + 80);
        cells.resize(80, Cell::default());
        cells[79].set_hyperlink(Some(HyperlinkId(7)));
        *grid.row_mut(row) = Line::from_flat(cells);
    }
    grid.scroll_up(1);
    assert!(grid.capacity_excess_is_material());
    grid
}

#[test]
fn optional_compaction_only_shrinks_unpinned_rows() {
    // Vary only the outstanding references. Releasing them must allow the next pass to compact.
    for pinned in [false, true] {
        let mut grid = linked_rows_with_spare_capacity();
        let history = grid.freeze_row(0).unwrap();
        let visible = grid.freeze_row(1).unwrap();
        let reserved = history.approx_capacity_byte_size();
        let live = history.approx_byte_size();
        let before = grid.retained_amount();
        assert!(reserved > live && history.fat_attribute_bytes() > 0);
        assert_eq!(visible.approx_capacity_byte_size(), reserved);
        let held = pinned.then_some([history, visible]);
        grid.enforce_retained_capacity_budget();
        for abs in 0..2 {
            let current = grid.freeze_row(abs).unwrap();
            if let Some(rows) = &held {
                assert!(Arc::ptr_eq(&rows[abs as usize], &current), "absolute row {abs}");
            }
            assert_eq!(current.approx_capacity_byte_size(), if pinned { reserved } else { live });
            assert_eq!(current[79].hyperlink(), Some(HyperlinkId(7)));
        }
        if pinned {
            assert_eq!(grid.retained_amount(), before);
        }
        assert!(grid.scrollback.totals_match_rows());
        assert_eq!(grid.retained_amount_by_region().total(), grid.retained_amount());
        drop(held);
        grid.enforce_retained_capacity_budget();
        assert_eq!(grid.retained_amount().bytes, before.bytes - 2 * (reserved - live));
        assert!(grid.scrollback.totals_match_rows());
    }
}

#[test]
fn pinned_history_remains_chargeable_and_evictable_under_the_byte_budget() {
    // The reservation alone puts history over budget. A pinned allocation cannot be shrunk,
    // but its history entry can be evicted while the frame continues to read the line.
    let mut grid = Grid::new(80, 2);
    let mut cells = Vec::with_capacity(MAX_GRID_CELLS as usize);
    cells.resize(80, Cell::default());
    cells[79].set_hyperlink(Some(HyperlinkId(7)));
    // A scroll would evict such a row at once, so it goes to history directly.
    grid.scrollback.push_back(RowSlot::Owned(Line::from_flat(cells)));
    let frozen = grid.freeze_row(0).unwrap();
    let budget = MAX_GRID_CELLS as usize * std::mem::size_of::<Cell>();
    assert!(grid.retained_amount().bytes > budget);
    grid.enforce_retained_capacity_budget();
    assert_eq!(grid.budget_trimmed_rows(), 1);
    assert!(grid.retained_amount().bytes <= budget);
    assert_eq!(grid.scrollback.totals(), RowCost::default());
    assert_eq!(frozen[79].hyperlink(), Some(HyperlinkId(7)));
}

#[test]
fn v120_grid_aggregate_retention_has_one_governor() {
    // The baseline invariant this sentinel was placed for: one figure covers
    // everything a grid retains, and it is the same figure the grid enforces
    // its own budget against. Two accounting paths that can disagree is the
    // failure this exists to prevent.
    let mut grid = Grid::new(80, 24);
    let empty = grid.retained_amount();
    assert_eq!(empty.items, 24, "a fresh grid retains its visible rows");

    grid.set_scrollback_limit(500);
    for row in 0..600 {
        for column in 0..40 {
            grid.put_char(
                char::from(b'a' + (column % 26) as u8),
                Color::Default,
                Color::Default,
                CellFlags::empty(),
            );
            let _ = row;
        }
        grid.linefeed();
    }

    let filled = grid.retained_amount();
    assert!(filled.bytes > empty.bytes, "scrollback growth is reflected in retained bytes");
    assert!(filled.items > empty.items, "scrollback growth is reflected in retained rows");

    // The reported figure is the enforced figure: it never exceeds the budget
    // the grid clamps itself to.
    let budget_bytes = MAX_GRID_CELLS as usize * std::mem::size_of::<Cell>();
    assert!(
        filled.bytes <= budget_bytes,
        "retained {} bytes exceeds the {} byte budget the grid enforces",
        filled.bytes,
        budget_bytes
    );

    // Alternate-screen storage is counted in the same aggregate rather than
    // escaping it.
    grid.enter_alt_screen();
    for _ in 0..24 {
        for _ in 0..40 {
            grid.put_char('z', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.linefeed();
    }
    let with_alt = grid.retained_amount();
    assert!(
        with_alt.items > filled.items,
        "alternate-screen rows join the aggregate rather than escaping it"
    );
    assert!(
        with_alt.bytes <= budget_bytes,
        "the aggregate still respects the enforced budget with an alternate screen"
    );

    // Leaving the alternate screen returns to the primary aggregate.
    grid.leave_alt_screen();
    let restored = grid.retained_amount();
    assert!(restored.items <= with_alt.items, "leaving the alternate screen releases its rows");
}

#[test]
fn retained_amount_tracks_trimming_back_down() {
    // Retention has to fall when history is trimmed, or a governor would hold
    // a charge for storage that was already given back.
    let mut grid = Grid::new(40, 10);
    grid.set_scrollback_limit(200);
    for _ in 0..250 {
        for _ in 0..20 {
            grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.linefeed();
    }
    let grown = grid.retained_amount();

    grid.set_scrollback_limit(10);
    let trimmed = grid.retained_amount();

    assert!(
        trimmed.items < grown.items,
        "trimming history must reduce retained rows: {} -> {}",
        grown.items,
        trimmed.items
    );
}

// ---------------------------------------------------------------------------
// Rare-attribute box accounting
//
// `Cell` keeps hyperlink ids, grapheme extras, and non-default underline
// metadata behind `Option<Box<FatAttributes>>`. Row capacity accounting
// multiplies by `size_of::<Cell>()`, which counts the pointer slot and not the
// allocation behind it.
// ---------------------------------------------------------------------------

/// Linked cells must move the reported figure.
///
/// Each linked cell allocates a `FatAttributes` box that `size_of::<Cell>()`
/// does not see, so a screen of OSC 8 links must raise
/// `retained_amount().bytes` by at least those boxes.
#[test]
fn linking_cells_moves_the_retained_figure() {
    let mut grid = Grid::new(80, 24);
    let plain = grid.retained_amount().bytes;

    let mut linked = 0usize;
    for _ in 0..24 {
        for _ in 0..80 {
            grid.put_char_linked(
                'x',
                Color::Default,
                Color::Default,
                CellFlags::empty(),
                Some(HyperlinkId(1)),
            );
            linked += 1;
        }
    }

    let after = grid.retained_amount().bytes;
    let delta = after.saturating_sub(plain);
    let fat = std::mem::size_of::<sonicterm_types::FatAttributes>();

    assert!(
        delta > 0,
        "linking {linked} cells allocated {} bytes and moved the reported figure by 0",
        linked * fat
    );
    // Cluster storage may collapse identical runs, so the figure is bounded
    // above by one box per cell rather than equal to it. Assert the shape,
    // not an exact count that storage form would make brittle.
    assert!(
        delta <= linked * fat,
        "reported {delta} bytes for at most {} of boxes — over-counting suggests \
         logical columns are being counted instead of stored cells",
        linked * fat
    );
}

/// Grapheme extras allocate the same box with no hyperlink involved.
///
/// Worth pinning separately: the excuse for excluding this figure was that the
/// hyperlink registry meters it. The registry meters URI *strings*. A cell
/// carrying only combining marks has no registry entry at all, so nothing else
/// in the process accounts for its box.
#[test]
fn grapheme_extras_are_counted_though_no_hyperlink_exists() {
    let mut grid = Grid::new(80, 24);
    let plain = grid.retained_amount().bytes;

    // A base character followed by combining marks lands in `extras`.
    for _ in 0..24 {
        for _ in 0..80 {
            grid.put_char('e', Color::Default, Color::Default, CellFlags::empty());
            grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
        }
    }

    let after = grid.retained_amount().bytes;
    assert!(
        after > plain,
        "combining marks allocate a rare-attribute box with no hyperlink and no \
         registry entry; nothing else in the process meters it"
    );
}

/// Clearing a linked cell must return the bytes.
///
/// A figure that only rises is a figure that will eventually read as a leak
/// whether or not one exists.
#[test]
fn clearing_linked_cells_returns_their_bytes() {
    let mut grid = Grid::new(80, 24);
    let plain = grid.retained_amount().bytes;

    for _ in 0..24 {
        for _ in 0..80 {
            grid.put_char_linked(
                'x',
                Color::Default,
                Color::Default,
                CellFlags::empty(),
                Some(HyperlinkId(1)),
            );
        }
    }
    let linked = grid.retained_amount().bytes;
    assert!(linked > plain, "precondition: linking raised the figure");

    // Overwrite every cell with plain content.
    grid.cursor = Pos { row: 0, col: 0 };
    for _ in 0..24 {
        for _ in 0..80 {
            grid.put_char('y', Color::Default, Color::Default, CellFlags::empty());
        }
    }

    let cleared = grid.retained_amount().bytes;
    assert!(
        cleared < linked,
        "overwriting linked cells with plain ones must return their boxes: \
         {cleared} vs {linked}"
    );
}

// ---------------------------------------------------------------------------
// Adjacent-resize capacity reclamation
//
// Growing a row by one column doubles its `Vec`; shrinking back truncates the
// length and keeps the capacity. Per row that excess is trivial. In aggregate
// over a populated scrollback it is not.
// ---------------------------------------------------------------------------

/// The regions must sum to the total, in every state the grid can be in.
///
/// This is what makes splitting the charge safe: if the parts did not sum to
/// the whole, attributing them to separate classes would silently change how
/// much is charged, not just where. A governor would then be reading a
/// different number than the one every existing test pins.
#[test]
fn region_amounts_sum_to_the_retained_total() {
    let mut grid = Grid::new(80, 24);

    let states: [(&str, fn(&mut Grid)); 5] = [
        ("empty", |_| {}),
        ("visible content", |target| {
            for _ in 0..20 {
                for _ in 0..70 {
                    target.put_char('x', Color::Default, Color::Default, CellFlags::empty());
                }
                target.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
            }
        }),
        ("populated scrollback", |target| {
            for _ in 0..500 {
                for _ in 0..70 {
                    target.put_char('y', Color::Default, Color::Default, CellFlags::empty());
                }
                target.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
            }
        }),
        ("alternate screen active", |target| target.enter_alt_screen()),
        ("back to primary", |target| target.leave_alt_screen()),
    ];

    for (name, step) in states {
        step(&mut grid);
        let regions = grid.retained_amount_by_region();
        let total = grid.retained_amount();
        assert_eq!(
            regions.total(),
            total,
            "regions must sum to the total in state '{name}': \
             visible={:?} history={:?} alternate={:?}",
            regions.visible,
            regions.history,
            regions.alternate
        );
    }
}

/// Entering an alternate screen must move bytes into the alternate region,
/// not merely leave them in history.
///
/// This is the attribution the split exists for: the saved primary is what an
/// operator would want to see separated, because it is memory held for a
/// screen the user is not currently looking at.
#[test]
fn entering_an_alternate_screen_attributes_the_saved_primary_separately() {
    let mut grid = Grid::new(80, 24);
    for _ in 0..500 {
        for _ in 0..70 {
            grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }

    let before = grid.retained_amount_by_region();
    assert_eq!(before.alternate, ResourceAmount::default(), "no alternate screen yet");
    assert!(before.history.bytes > 0, "precondition: history holds the scrollback");

    grid.enter_alt_screen();
    let during = grid.retained_amount_by_region();

    assert!(
        during.alternate.bytes > 0,
        "the saved primary must be attributed to the alternate region, not left in history"
    );
    assert!(
        during.history.bytes < before.history.bytes,
        "and history must no longer be carrying it: {} vs {}",
        during.history.bytes,
        before.history.bytes
    );

    grid.leave_alt_screen();
    let after = grid.retained_amount_by_region();
    assert_eq!(after.alternate, ResourceAmount::default(), "leaving must clear the region");
}

/// Row containers are counted, not only the cells they point at.
///
/// A `VecDeque<Line>` reserves `Line` headers independently of the cell
/// storage each points at, and nothing else in the process counts them. The
/// figure is small — 0.68% on a full 200×50 grid — and is counted for the same
/// reason the rare-attribute boxes are: "small" was the answer there too,
/// before measurement made it 1.67× the reported total.
#[test]
fn row_containers_are_counted_in_the_retained_figure() {
    let mut grid = Grid::new(80, 24);
    let empty = grid.retained_amount().bytes;

    // Grow the scrollback so the deque reserves materially more slots.
    for _ in 0..2_000 {
        for _ in 0..70 {
            grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    let full = grid.retained_amount().bytes;

    let line = std::mem::size_of::<RowSlot>();
    let container = (grid.visible.capacity() + grid.scrollback.capacity()) * line
        + grid.dirty_rows.capacity() * std::mem::size_of::<bool>()
        + grid.dirty_stamps.capacity() * std::mem::size_of::<u64>()
        + grid.row_content_seq.capacity() * std::mem::size_of::<u64>();
    assert!(container > 0, "precondition: the deques reserved slots");

    let cells: usize =
        grid.rows_iter().chain(grid.scrollback_iter()).map(Line::approx_capacity_byte_size).sum();

    assert!(
        full > cells,
        "the reported figure must exceed cell storage alone; containers and boxes are \
         grid-owned and counted by nothing else"
    );
    assert!(full > empty, "filling the grid must move the figure");
}

/// Adding the container term must not break the region split.
///
/// The three regions sum to the total, and that property is what lets them be
/// charged to separate classes. A term added to the total and not to a region
/// would silently change how much is charged.
#[test]
fn container_bytes_keep_the_region_split_exact() {
    let mut grid = Grid::new(80, 24);
    for _ in 0..300 {
        for _ in 0..70 {
            grid.put_char('y', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid.enter_alt_screen();

    assert_eq!(
        grid.retained_amount_by_region().total(),
        grid.retained_amount(),
        "regions must still sum to the total with containers counted"
    );
}

/// The saved primary's own containers are counted, not just its rows.
///
/// Entering an alternate screen boxes the whole primary `Grid`: its two deque
/// spines, dirty bitset, row-content stamps, prompt ring, and the struct itself.
/// Counting only the rows leaves the rest held but unreported.
///
/// Pinned here rather than in the counting-allocator suite because the term is
/// fixed-size — measured at 232 bytes — and the allocations the test harness
/// makes inside a measurement window are larger than that. At this level no
/// allocator is involved and the figure is exact.
#[test]
fn entering_an_alternate_screen_counts_the_saved_primarys_containers() {
    let mut grid = Grid::new(80, 24);
    for _ in 0..300 {
        for _ in 0..70 {
            grid.put_char('y', Color::Default, Color::Default, CellFlags::empty());
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid.enter_alt_screen();

    let saved = grid.alt_screen.as_ref().expect("the alternate screen holds the saved primary");
    let saved_rows = saved.visible.capacity().saturating_add(saved.scrollback.capacity())
        * std::mem::size_of::<RowSlot>();
    let saved_dirty = saved.dirty_rows.capacity() * std::mem::size_of::<bool>()
        + saved.dirty_stamps.capacity() * std::mem::size_of::<u64>();
    let saved_content_stamps = saved.row_content_seq.capacity() * std::mem::size_of::<u64>();
    let saved_prompts = saved.prompts.capacity() * std::mem::size_of::<PromptRegion>();
    let expected_saved = saved_rows
        + saved_dirty
        + saved_content_stamps
        + saved_prompts
        + std::mem::size_of::<Grid>();

    let live_rows = grid.visible.capacity().saturating_add(grid.scrollback.capacity())
        * std::mem::size_of::<RowSlot>();
    let live_dirty = grid.dirty_rows.capacity() * std::mem::size_of::<bool>()
        + grid.dirty_stamps.capacity() * std::mem::size_of::<u64>();
    let live_content_stamps = grid.row_content_seq.capacity() * std::mem::size_of::<u64>();

    assert!(
        expected_saved > saved_rows,
        "precondition: the non-row terms must be non-zero or this asserts nothing"
    );
    assert_eq!(
        grid.container_bytes(),
        live_rows + live_dirty + live_content_stamps + expected_saved,
        "the saved primary's spines, dirty bitset, content stamps, prompt ring and struct are \
         all memory held while the alternate screen shows, and all must be counted"
    );
}

/// Grapheme extras move the reported figure.
///
/// A cell's trailing zero-width codepoints live in a `Box<str>` behind the
/// rare-attribute box. A figure built from `size_of::<FatAttributes>()` alone
/// reports a screen of accented text identically to a screen of plain text,
/// while the accented one holds a separate allocation per cell.
#[test]
fn grapheme_extras_move_the_reported_figure() {
    fn screen_with_marks(marks: usize) -> usize {
        let mut grid = Grid::new(80, 24);
        for _ in 0..24 {
            for _ in 0..80 {
                grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
                for _ in 0..marks {
                    // U+0301 COMBINING ACUTE ACCENT: zero width, 2 bytes UTF-8.
                    grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
                }
            }
        }
        grid.retained_amount().bytes
    }

    let plain = screen_with_marks(0);
    let light = screen_with_marks(8);
    let heavy = screen_with_marks(24);

    assert!(
        light > plain,
        "a screen of accented text holds an allocation per cell that plain text does not, \
         so it must report above it (plain {plain}, accented {light})"
    );
    assert!(
        heavy > light,
        "the figure must scale with the payload rather than being a per-cell constant \
         ({light} at 8 marks, {heavy} at 24)"
    );
}

/// History's running totals stay equal to a walk over its rows through every way history changes
/// outside a resize: scrolls past the limit (eviction and recycled rows), linked and blank rows
/// (trimmed and clustered storage), a lowered limit, a budget trim, a capacity shrink, clearing,
/// and the saved primary's own history across an alternate-screen stay.
#[test]
fn history_totals_track_every_history_change() {
    let check = |grid: &Grid, context: &str| {
        assert!(grid.scrollback.totals_match_rows(), "{context}: history totals drifted");
        if let Some(primary) = grid.alt_screen.as_deref() {
            assert!(primary.scrollback.totals_match_rows(), "{context}: saved primary drifted");
        }
    };
    let mut grid = Grid::new(20, 4);
    grid.set_scrollback_limit(30);
    let link = Some(crate::hyperlink::HyperlinkId(3));
    for line in 0..80 {
        for column in 0..(line % 21) {
            let linked = if column % 3 == 0 { link } else { None };
            grid.put_char_linked('x', Color::Default, Color::Default, CellFlags::empty(), linked);
        }
        grid.carriage_return();
        grid.linefeed();
        check(&grid, &format!("after line {line}"));
    }
    grid.set_scrollback_limit(12);
    check(&grid, "after lowering the limit");
    grid.enter_alt_screen();
    for _ in 0..10 {
        grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
        grid.linefeed();
    }
    check(&grid, "on the alternate screen");
    grid.resize(9, 3);
    check(&grid, "after a resize under the alternate screen");
    grid.leave_alt_screen();
    check(&grid, "after leaving the alternate screen");
    grid.enforce_retained_capacity_budget();
    check(&grid, "after a budget check");
    grid.trim_scrollback_to_reported_budget(0);
    check(&grid, "after a budget trim");
    grid.scrollback.shrink_rows();
    check(&grid, "after shrinking history rows");
    grid.clear_scrollback();
    check(&grid, "after clearing history");
    assert_eq!(grid.scrollback.totals(), crate::history::RowCost::default());
}

/// The figures retention reports equal a full walk of every row: `retained_amount` and
/// `retained_amount_by_region` read history's running totals, and must report exactly what summing
/// the rows reports, on both screens.
#[test]
fn reported_amounts_equal_a_full_walk() {
    let walk = |grid: &Grid| -> (usize, usize) {
        let rows = grid.rows_iter().chain(grid.scrollback.iter());
        let saved = grid
            .alt_screen
            .as_deref()
            .into_iter()
            .flat_map(|primary| primary.rows_iter().chain(primary.scrollback.iter()));
        let all: Vec<&Line> = rows.chain(saved).collect();
        (
            all.iter().map(|row| row.approx_capacity_byte_size()).sum(),
            all.iter().map(|row| row.fat_attribute_bytes()).sum(),
        )
    };
    let mut grid = Grid::new(16, 3);
    grid.set_scrollback_limit(40);
    for line in 0..60 {
        let link = (line % 2 == 0).then_some(crate::hyperlink::HyperlinkId(1));
        for _ in 0..(line % 17) {
            grid.put_char_linked('q', Color::Default, Color::Default, CellFlags::empty(), link);
        }
        grid.carriage_return();
        grid.linefeed();
    }
    grid.enter_alt_screen();
    let (capacity, fat) = walk(&grid);
    let prompts = grid.prompts.capacity() * std::mem::size_of::<PromptRegion>();
    let expected = capacity + fat + prompts + grid.container_bytes();
    assert_eq!(grid.retained_amount().bytes, expected, "alternate: retained_amount");
    let regions = grid.retained_amount_by_region();
    let total = regions.visible.bytes + regions.history.bytes + regions.alternate.bytes;
    assert_eq!(total, expected, "alternate: regions sum to the walk");
    grid.leave_alt_screen();
    let (capacity, fat) = walk(&grid);
    let prompts = grid.prompts.capacity() * std::mem::size_of::<PromptRegion>();
    let expected = capacity + fat + prompts + grid.container_bytes();
    assert_eq!(grid.retained_amount().bytes, expected, "primary: retained_amount");
    let history_walk: usize = grid
        .scrollback
        .iter()
        .map(|row| row.approx_capacity_byte_size() + row.fat_attribute_bytes())
        .sum();
    assert_eq!(grid.retained_amount_by_region().history.bytes, history_walk, "primary: history");
}

/// A frozen screen still consumes the heap after a writer replaces all of its rows.
/// The active grid fits by itself, but its history must yield to the displaced payload.
#[test]
fn leased_rows_reduce_the_history_budget() {
    for alternate in [false, true] {
        let mut grid = Grid::new(80, 3);
        for _ in 0..100 {
            grid.row_mut(0)[0].ch = 'h';
            grid.scroll_up(1);
        }
        if alternate {
            grid.enter_alt_screen();
        }
        let held = grid.freeze_view(None);
        for row in 0..grid.rows {
            grid.row_mut(row)[0].ch = 'x';
        }
        let grid_only = grid.retained_amount().bytes;
        let history = grid.primary_screen().scrollback_len();
        assert!(history > 0);
        grid.trim_scrollback_to_reported_budget(grid_only + 1024);
        assert!(grid.primary_screen().scrollback_len() < history, "leased rows escaped trim");
        assert_eq!(held.row_at_abs(held.view_top_abs()).unwrap()[0].ch, ' ');
        assert_eq!(grid.row(0)[0].ch, 'x');
        let evicted = grid.scrollback_evicted();
        assert!(evicted > 0);
        if alternate {
            grid.leave_alt_screen();
            assert_eq!(grid.scrollback_evicted(), evicted);
        }
    }
}

/// Preflight must not promote rows or promise a second full screen fits beside pinned storage.
#[test]
fn view_admission_counts_new_headers_and_detects_irreducible_screens() {
    let mut grid = Grid::new(80, 3);
    let before = grid.retained_amount().bytes + grid.view_retention().retained_amount().bytes;
    let first_cost = grid.view_allocation_bytes(None);
    assert_eq!(
        grid.retained_amount().bytes + grid.view_retention().retained_amount().bytes,
        before
    );
    let view = grid.freeze_view(None);
    let charged = grid.retained_amount().bytes + grid.view_retention().retained_amount().bytes;
    assert_eq!(charged, before + first_cost);
    let second_cost = grid.view_allocation_bytes(None);
    assert!(second_cost < first_cost);
    let next = grid.freeze_view(None);
    assert_eq!(
        grid.retained_amount().bytes + grid.view_retention().retained_amount().bytes,
        charged + second_cost
    );
    drop((view, next));

    let mut full = Grid::new(4096, 128);
    let budget = MAX_GRID_CELLS as usize * std::mem::size_of::<Cell>();
    let held = full.freeze_view(None);
    for row in 0..full.rows {
        full.row_mut(row)[0].ch = 'x';
    }
    full.enforce_retained_capacity_budget();
    let primary = full.retained_amount().bytes + full.view_retention().retained_amount().bytes;
    assert!(primary > budget && full.scrollback_len() == 0);
    drop(held);
    full.enter_alt_screen();
    let both = full.retained_amount().bytes + full.view_retention().retained_amount().bytes;
    assert!(both > budget && full.primary_screen().scrollback_len() == 0);
}

/// Two generations of maximum-width rows can outlive the entire history. Only the
/// oldest history is expendable; neither screen nor any reader may pay for the excess.
#[test]
fn view_bound_maximum_generations_exhaust_history_before_retaining_a_residual() {
    let budget = MAX_GRID_CELLS as usize * size_of::<Cell>();
    for reverse in [false, true] {
        let mut grid = Grid::new(4096, 128);
        let receipt = grid.view_retention();
        let empty = receipt.retained_amount();
        // A history prefix plus live rows makes eviction and COW transfer different
        // parts of the same viewport. A colored first cell and the last one keep each ejected row flat.
        for row in 0..grid.rows {
            grid.row_mut(row)[0] = tinted(' ');
            grid.row_mut(row)[4095].ch = 'h';
        }
        grid.scroll_up(65);
        assert_eq!(grid.scrollback_len(), 65);
        assert!(grid.scrollback_iter().all(|row| row.storage().is_flat()));
        for row in 0..grid.rows {
            grid.row_mut(row)[4095].ch = 'a';
        }
        let freeze = |grid: &mut Grid, top| {
            let content = grid.row_content_seq.clone();
            let dirty = grid.dirty_stamps.clone();
            let flags = grid.dirty_rows.clone();
            let revision = grid.revision();
            let view = grid.freeze_view(top);
            assert!(view.matches_grid(grid));
            assert_eq!(grid.row_content_seq, content);
            assert_eq!(grid.dirty_stamps, dirty);
            assert_eq!(grid.dirty_rows, flags);
            assert_eq!(grid.revision(), revision);
            for slot in 0..grid.rows {
                let abs = view.slot_abs(slot).unwrap();
                assert_eq!(view.row_content_seq_at_abs(abs), grid.row_content_seq_at_abs(abs));
                let live = abs.checked_sub(grid.scrollback_len() as u64);
                assert_eq!(view.slot_dirty_stamp(slot), live.map(|row| dirty[row as usize]));
                assert_eq!(view.is_row_dirty(slot), flags[usize::from(slot)]);
            }
            view
        };
        grid.clear_dirty();
        let first = freeze(&mut grid, Some(0));
        let first_slots = receipt.retained_amount().bytes - empty.bytes;
        let row_bytes = SharedLine::BYTES + 4096 * size_of::<Cell>();
        for row in 0..grid.rows {
            grid.row_mut(row)[4095].ch = 'b';
        }
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + first_slots + 63 * row_bytes);
        let second = freeze(&mut grid, None);
        let second_stamps = grid.dirty_stamps.clone();
        let second_content = grid.row_content_seq.clone();
        for row in 0..grid.rows {
            grid.row_mut(row)[4095].ch = 'c';
        }
        let dirty = grid.dirty_stamps.clone();
        let content = grid.row_content_seq.clone();
        grid.enforce_retained_capacity_budget();
        assert_eq!((grid.scrollback_len(), grid.budget_trimmed_rows()), (0, 65));
        assert_eq!(grid.scrollback_evicted(), 65);
        assert_eq!(grid.dirty_stamps, dirty);
        assert_eq!(grid.row_content_seq, content);
        let generation = first_slots + 128 * row_bytes;
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + 2 * generation);
        assert!(grid.retained_with_views() > budget);
        grid.goto(127, 0);
        grid.enter_alt_screen();
        assert!(grid.is_alt());
        assert_eq!(grid.primary_screen().scrollback_len(), 0);
        assert!(grid.primary_screen().rows_iter().all(|row| row[4095].ch == 'c'));
        grid.resize(80, 128);
        grid.resize(4096, 128);
        assert!(grid.retained_with_views() > budget);
        assert_eq!(grid.primary_screen().scrollback_len(), 0);
        grid.leave_alt_screen();
        // The narrow screen needed far more rows than fit beside the views, so its oldest ones went.
        assert!(grid.scrollback_evicted() > 65);
        for slot in 0..128 {
            let index = usize::from(slot);
            let abs = second.slot_abs(slot).unwrap();
            assert_eq!(
                first.row_at_abs(u64::from(slot)).unwrap()[4095].ch,
                if slot < 65 { 'h' } else { 'a' }
            );
            assert!(!first.is_row_dirty(slot));
            assert_eq!(second.row_at_abs(abs).unwrap()[4095].ch, 'b');
            assert_eq!(second.row_content_seq_at_abs(abs), Some(second_content[index]));
            assert_eq!(second.slot_dirty_stamp(slot), Some(second_stamps[index]));
            assert!(second.is_row_dirty(slot));
        }
        let (early, late) = if reverse { (second, first) } else { (first, second) };
        drop(early);
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + generation);
        assert!(grid.retained_with_views() > budget && grid.scrollback_len() == 0);
        drop(late);
        assert_eq!(receipt.retained_amount(), empty);
        assert!(grid.retained_with_views() < budget);
        grid.scroll_up(1);
        grid.enforce_retained_capacity_budget();
        assert_eq!(grid.scrollback_len(), 1, "history can grow again after release");
    }
}

/// A caller may reserve far more than the logical row. Normalize only displayed,
/// uniquely owned rows, including history and a shared header whose last reader left.
#[test]
fn view_bound_normalizes_excess_capacity_before_pinning() {
    for history in [false, true] {
        for reused in [false, true] {
            let mut grid = Grid::new(80, 1);
            if reused {
                drop(grid.freeze_view(None));
            }
            let cells = grid.row_mut(0).as_vec_mut();
            cells.reserve_exact(1_000_000 - cells.len());
            cells[79].set_hyperlink(Some(HyperlinkId(7)));
            cells[79].set_extras(Some("\u{0301}".into()));
            let extras = cells[79].extras().unwrap().as_ptr();
            if history {
                grid.scroll_up(1);
                let visible = grid.freeze_view(None);
                assert!(
                    grid.scrollback_row(0).unwrap().approx_capacity_byte_size()
                        >= 1_000_000 * size_of::<Cell>()
                );
                drop(visible);
            }
            let before = grid.retained_with_views();
            let reserved = grid.row_at_abs(0).unwrap().approx_capacity_byte_size();
            let cost = grid.view_allocation_bytes(Some(0));
            let dirty = grid.dirty_stamps.clone();
            let stamp = grid.row_content_seq_at_abs(0);
            assert_eq!(grid.retained_with_views(), before);
            let view = grid.freeze_view(Some(0));
            let row = view.row_at_abs(0).unwrap();
            assert_eq!(row.approx_capacity_byte_size(), 80 * size_of::<Cell>());
            assert_eq!(row[79].extras().unwrap().as_ptr(), extras);
            assert_eq!(
                grid.retained_with_views(),
                before + cost - (reserved - row.approx_byte_size())
            );
            assert!(grid.scrollback.totals_match_rows());
            assert_eq!(grid.dirty_stamps, dirty);
            assert_eq!(view.row_content_seq_at_abs(0), stamp);
            let next = grid.freeze_view(Some(0));
            assert!(std::ptr::eq(row, next.row_at_abs(0).unwrap()));
            assert!(std::ptr::eq(row, grid.row_at_abs(0).unwrap()));
            grid.enforce_retained_capacity_budget();
            assert_eq!(grid.scrollback_len(), usize::from(history));
            assert_eq!(row[79].hyperlink(), Some(HyperlinkId(7)));
            assert_eq!(grid.retained_amount_by_region().total(), grid.retained_amount());
        }
    }
}

/// An existing reader is a hard ownership boundary even when its payload has spare capacity.
/// Preserve the ordinary adjacent-resize growth band when a unique row is captured too.
#[test]
fn view_bound_never_detaches_a_pinned_row_for_compaction() {
    let mut grid = linked_rows_with_spare_capacity();
    let history = grid.freeze_row(0).unwrap();
    let live = grid.freeze_row(1).unwrap();
    let before = grid.retained_amount();
    let view = grid.freeze_view(Some(0));
    assert!(std::ptr::eq(view.row_at_abs(0).unwrap(), &history.line));
    assert!(std::ptr::eq(view.row_at_abs(1).unwrap(), &live.line));
    assert_eq!(grid.retained_amount(), before);
    drop((history, live, view));
    let normalized = grid.freeze_view(Some(0));
    for abs in 0..2 {
        let row = normalized.row_at_abs(abs).unwrap();
        assert_eq!(row.approx_capacity_byte_size(), row.approx_byte_size());
    }
    assert!(grid.scrollback.totals_match_rows());

    let mut grid = Grid::new(80, 1);
    let cells = grid.row_mut(0).as_vec_mut();
    cells.reserve_exact(80);
    let capacity = cells.capacity();
    let view = grid.freeze_view(None);
    assert_eq!(view.row_at_abs(0).unwrap().as_vec().capacity(), capacity);
}

// A second RowSlot would transfer the same pinned allocation twice. The two implementations
// make check ambiguous if the writer becomes Clone, including in a test-only build.
const _: fn() = || {
    trait AmbiguousIfClone<Marker> {
        fn check() {}
    }
    impl<T> AmbiguousIfClone<()> for T {}
    #[allow(dead_code)]
    struct ImplementsClone;
    impl<T: Clone> AmbiguousIfClone<ImplementsClone> for T {}
    let _ = <RowSlot as AmbiguousIfClone<_>>::check;
};

/// A test snapshot of a visible row is not another writer. Dropping the snapshot and then
/// the grid while a reader pins the row must transfer the backing allocation only once.
#[test]
fn pinned_row_snapshot_does_not_duplicate_the_writer_charge() {
    let mut grid = Grid::new(80, 1);
    grid.row_mut(0)[0].set_hyperlink(Some(HyperlinkId(7)));
    let receipt = grid.view_retention();
    let baseline = receipt.retained_amount();
    let view = grid.freeze_view(None);
    let snapshot = grid.row(0).clone();
    assert_eq!(&snapshot, view.row_at_abs(0).unwrap());
    drop(snapshot);
    drop(grid);
    assert_eq!(view.row_at_abs(0).unwrap()[0].hyperlink(), Some(HyperlinkId(7)));
    drop(view);
    assert_eq!(receipt.retained_amount(), baseline, "duplicate writer charge");
}

/// Start the final reader release and the writer's overwrite or teardown together. The
/// shared gauge must return to its counter-only baseline regardless of which thread wins.
#[test]
fn final_view_release_races_overwrite_and_grid_drop() {
    for overwrite in [true, false] {
        let mut grid = Grid::new(80, 4);
        grid.row_mut(0)[0].set_extras(Some("\u{0301}".into()));
        let receipt = grid.view_retention();
        let baseline = receipt.retained_amount();
        let view = grid.freeze_view(None);
        let start = std::sync::Barrier::new(2);
        let surviving_grid = std::thread::scope(|scope| {
            let barrier = &start;
            scope.spawn(move || {
                barrier.wait();
                drop(view);
            });
            start.wait();
            if overwrite {
                grid.row_mut(0)[0] = Cell::default();
                Some(grid)
            } else {
                drop(grid);
                None
            }
        });
        assert_eq!(receipt.retained_amount(), baseline, "overwrite={overwrite}");
        drop(surviving_grid);
        assert_eq!(receipt.retained_amount(), baseline);
    }
}
