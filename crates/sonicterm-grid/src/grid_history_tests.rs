use super::*;

/// Each region's start row, end row and exit code, the fields these history tests pin.
fn region_rows(grid: &Grid) -> Vec<(Option<u64>, Option<u64>, Option<i32>)> {
    grid.prompts().map(|region| (region.start_row, region.end_row, region.exit_code)).collect()
}

#[test]
fn history_prefix_removal_rebases_surviving_prompt_regions() {
    // Explicit limit reduction and ordinary FIFO eviction share prompt and eviction identity bookkeeping.
    for trim_by_limit in [true, false] {
        let mut grid = Grid::new(4, 2);
        grid.set_scrollback_limit(if trim_by_limit { 4 } else { 1 });
        grid.record_prompt_start();
        grid.goto(1, 0);
        grid.record_prompt_end(Some(0));
        grid.scroll_up(1);
        grid.record_prompt_start();
        grid.record_prompt_end(Some(7));
        let before = grid.scrollback_evicted();
        if trim_by_limit {
            grid.set_scrollback_limit(0);
        } else {
            grid.scroll_up(1);
        }
        let prompts: Vec<_> = grid.prompts().cloned().collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].start_row, Some(1));
        assert_eq!(prompts[0].end_row, Some(1));
        assert_eq!(prompts[0].exit_code, Some(7));
        assert_eq!(grid.scrollback_evicted(), before + 1);
    }
}

#[test]
fn clear_scrollback_preserves_live_stamps_and_rebases_prompt_identity() {
    // History erasure invalidates historical anchors without pretending the live rows changed content.
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(17);
    grid.record_prompt_start();
    grid.scroll_up(2);
    grid.goto(0, 0);
    grid.record_prompt_start();
    grid.goto(1, 0);
    grid.record_prompt_end(Some(3));
    for character in "live".chars() {
        grid.put_char(character, Color::Indexed(2), Color::Indexed(4), CellFlags::BOLD);
    }
    // Copy the logical lines, never the slots that own their view charges.
    let visible: Vec<_> = grid.rows_iter().cloned().collect();
    let stamps = grid.row_content_seq.clone();
    let cursor = grid.cursor;
    let sequence = grid.content_seq();
    let revision = grid.revision();
    let evicted = grid.scrollback_evicted();
    let epoch = grid.screen_epoch();
    grid.clear_dirty();

    grid.clear_scrollback();

    assert!(grid.scrollback.is_empty());
    assert_eq!(grid.scrollback.capacity(), 0);
    assert!(grid.rows_iter().eq(&visible), "clearing history changed live rows");
    assert_eq!(grid.row_content_seq, stamps);
    assert_eq!(grid.cursor, cursor);
    assert!(grid.pending_wrap());
    assert_eq!(grid.content_seq(), sequence);
    assert_eq!(grid.screen_epoch(), epoch);
    assert_ne!(grid.revision(), revision);
    assert_eq!(grid.dirty_count(), 2);
    assert_eq!(grid.scrollback_evicted(), evicted + 2);
    assert_eq!(grid.scrollback_limit, 17);
    assert_eq!(grid.rows_since_budget_check, 0);
    assert_eq!(region_rows(&grid), vec![(Some(0), Some(1), Some(3))]);
    grid.clear_dirty();
    let revision = grid.revision();
    grid.clear_scrollback();
    assert_eq!(grid.revision(), revision);
    assert_eq!(grid.dirty_count(), 0);
    assert_eq!(grid.scrollback_evicted(), evicted + 2);
    for _ in 0..18 {
        grid.scroll_up(1);
    }
    assert_eq!(grid.scrollback_len(), 17);
    assert_eq!(grid.scrollback_evicted(), evicted + 3);
}

#[test]
fn fifo_evictions_preserve_amortized_budget_check_cadence() {
    // Recycling an oldest row cannot reset the counter and indefinitely postpone retained-byte enforcement.
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(1);
    for _ in 0..ROWS_BETWEEN_BUDGET_CHECKS - 1 {
        grid.scroll_up(1);
    }
    assert_eq!(grid.rows_since_budget_check, ROWS_BETWEEN_BUDGET_CHECKS - 1);
    grid.scroll_up(1);
    assert_eq!(grid.rows_since_budget_check, 0);
    assert_eq!(grid.scrollback_evicted(), (ROWS_BETWEEN_BUDGET_CHECKS - 1) as u64);
}

#[test]
fn saved_primary_prompt_regions_follow_history_prefix_removal() {
    // Prompt coordinates follow their owning rows while alternate-screen history pressure trims the primary.
    let mut grid = Grid::new(4, 2);
    grid.record_prompt_start();
    grid.scroll_up(1);
    grid.goto(1, 0);
    grid.record_prompt_start();
    grid.record_prompt_end(Some(7));
    let evicted = grid.scrollback_evicted();
    grid.enter_alt_screen();
    assert_eq!(grid.prompts_len(), 0);
    grid.record_prompt_start();
    grid.set_scrollback_limit(0);
    assert_eq!(grid.scrollback_evicted(), evicted + 1);
    assert_eq!(grid.prompts().next().unwrap().start_row, Some(0));
    grid.leave_alt_screen();
    assert_eq!(grid.scrollback_evicted(), evicted + 1);
    assert_eq!(region_rows(&grid), vec![(Some(1), Some(1), Some(7))]);
}

#[test]
fn prompt_markers_track_scrollback_absolute_rows() {
    let mut grid = Grid::new(4, 2);
    grid.record_prompt_start();
    grid.linefeed();
    grid.record_prompt_end(Some(0));
    grid.linefeed();

    let prompts: Vec<_> = grid.prompts().collect();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].start_row, Some(0));
    assert_eq!(prompts[0].end_row, Some(1));
    assert_eq!(grid.prompt_visible_row(prompts[0]), None);
}

#[test]
fn saved_primary_history_evictions_fold_into_the_active_counter() {
    let mut grid = Grid::new(4, 2);
    grid.set_scrollback_limit(40);
    for _ in 0..20 {
        grid.scroll_up(1);
    }
    assert_eq!(grid.scrollback_len(), 20);
    let before = grid.scrollback_evicted();

    grid.enter_alt_screen();
    grid.set_scrollback_limit(4);

    assert_eq!(
        grid.scrollback_evicted() - before,
        16,
        "rows removed from the saved primary are removals from this pane's history"
    );
    grid.leave_alt_screen();
    assert_eq!(
        grid.scrollback_evicted() - before,
        16,
        "leaving the alternate screen must not lose or double-count folded evictions"
    );
}

#[test]
fn scrollback_limit_releases_outer_high_water_capacity() {
    let mut grid = Grid::new(1, 1);
    grid.scrollback_limit = 4096;
    let mut rows = VecDeque::with_capacity(4096);
    for _ in 0..4096 {
        rows.push_back(Line::flat_filled(1, Cell::default()));
    }
    grid.scrollback = crate::history::History::from_rows(rows);

    grid.set_scrollback_limit(8);

    assert_eq!(grid.scrollback_len(), 8);
    assert!(
        grid.scrollback_capacity() <= grid.scrollback_len().saturating_mul(2),
        "scrollback len {} retained outer capacity {}",
        grid.scrollback_len(),
        grid.scrollback_capacity()
    );
}

/// Bytes the grid's history holds, as the budget counts them.
fn history_bytes(grid: &Grid) -> usize {
    let cost = grid.scrollback.totals();
    cost.capacity + cost.fat + cost.shared
}

const BUDGET_BYTES: usize = MAX_GRID_CELLS as usize * size_of::<Cell>();

/// Print `rows` numbered lines of ordinary length on the last row, scrolling each into history.
fn print_rows(grid: &mut Grid, rows: usize) {
    for index in 0..rows {
        grid.goto(grid.rows - 1, 0);
        for character in format!("{index:08} -rw-r--r-- 1 user staff file.txt").chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
        grid.scroll_up(1);
    }
}

/// The columns of a row cost nothing, only its text does, so the depth asked for holds at any width.
#[test]
fn history_keeps_the_requested_rows_at_any_width() {
    for cols in [80, 200, 1_000] {
        let mut grid = Grid::new(cols, 24);
        grid.set_scrollback_limit(50_000);
        print_rows(&mut grid, 50_100);
        assert_eq!((grid.scrollback_len(), grid.budget_trimmed_rows()), (50_000, 0), "{cols}");
        assert!(grid.retained_amount().bytes < BUDGET_BYTES);
        let oldest: String =
            grid.scrollback_row(0).unwrap().iter().take(8).map(|cell| cell.ch).collect();
        // The first scroll of an empty screen has 23 blank rows above the text.
        assert_eq!(oldest, format!("{:08}", 50_100 - 50_000 - 23));
    }
}

/// Blank rows cost least, so they reach the row limit that holds for any request. Their slots must not
/// use up the budget, or a trim would drop rows that fit.
#[test]
fn history_has_a_row_limit_of_its_own() {
    let mut grid = Grid::new(80, 1);
    grid.set_scrollback_limit(usize::MAX);
    for _ in 0..MAX_SCROLLBACK_ROWS + 10 {
        grid.scroll_up(1);
    }
    assert_eq!(grid.scrollback_len(), MAX_SCROLLBACK_ROWS);
    assert_eq!(grid.budget_trimmed_rows(), 0);
}

/// Rows can be so wide and rich that a few hundred of them hold many times the budget. History gives up
/// its oldest rows after each such row, not at the next periodic check.
#[test]
fn wide_rich_history_never_passes_the_budget() {
    let mut grid = Grid::new(MAX_GRID_AXIS, 2);
    grid.set_scrollback_limit(usize::MAX);
    // No two cells of a row are equal, so a row cannot be stored as codes for a few cells.
    let rich: Vec<_> = (0..u32::from(MAX_GRID_AXIS))
        .map(|column| {
            let mut cell = Cell::plain('x', Color::Default, Color::Default, CellFlags::empty());
            let marks = (0..MAX_CELL_EXTRAS_BYTES / 2).map(|bit| {
                if bit < 12 && column >> bit & 1 == 1 {
                    '\u{301}'
                } else {
                    '\u{302}'
                }
            });
            cell.set_extras(Some(marks.collect::<String>().into_boxed_str()));
            cell
        })
        .collect();
    for _ in 0..200 {
        grid.row_mut(0).as_flat_slice_mut().clone_from_slice(&rich);
        grid.scroll_up(1);
        assert!(history_bytes(&grid) <= BUDGET_BYTES, "{} bytes", history_bytes(&grid));
    }
    assert!(grid.budget_trimmed_rows() > 0);
    assert!(grid.scrollback_len() > 0);
}

/// A full-screen program and the resizes while it runs take no history that fits.
#[test]
fn an_alternate_screen_leaves_history_that_fits() {
    let mut grid = Grid::new(200, 50);
    grid.set_scrollback_limit(20_000);
    print_rows(&mut grid, 10_000);
    let rows = grid.scrollback_len();
    grid.enter_alt_screen();
    grid.resize(120, 40);
    grid.resize(200, 50);
    assert_eq!(grid.primary_screen().scrollback_len(), rows);
    grid.leave_alt_screen();
    assert_eq!((grid.scrollback_len(), grid.scrollback_evicted()), (rows, 0));
}

#[test]
fn scrollback_limit_update_trims_saved_primary_while_alt_is_active() {
    let mut grid = Grid::new(4, 2);
    for character in "abcdefgh".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    grid.goto(1, 0);
    grid.linefeed();
    assert_eq!(grid.scrollback_len(), 1);

    grid.enter_alt_screen();
    grid.set_scrollback_limit(0);
    grid.leave_alt_screen();

    assert_eq!(grid.scrollback_len(), 0);
}

#[test]
fn alternate_screen_scrolling_does_not_retain_second_scrollback_budget() {
    let mut grid = Grid::new(4, 2);
    grid.enter_alt_screen();
    for _ in 0..100 {
        grid.scroll_up(1);
    }

    assert_eq!(grid.scrollback_len(), 0);
}

/// Both screens at the largest size fill the budget, so the saved primary's history has to go, and is
/// counted.
#[test]
fn primary_and_alternate_storage_share_one_byte_budget() {
    let mut grid = Grid::new(u16::MAX, u16::MAX);
    grid.set_scrollback_limit(usize::MAX);
    print_rows(&mut grid, 100);
    assert_eq!(grid.scrollback_len(), 100);
    grid.enter_alt_screen();
    assert_eq!(grid.primary_screen().scrollback_len(), 0);
    assert_eq!((grid.scrollback_evicted(), grid.budget_trimmed_rows()), (100, 100));
}

/// Only a byte-budget trim advances `budget_trimmed_rows`: at-capacity scrolling and a clear
/// evict rows without counting, and the trim counts exactly the rows it dropped.
#[test]
fn budget_trimmed_rows_counts_only_byte_budget_trims() {
    let mut grid = Grid::new(10, 3);
    grid.set_scrollback_limit(100);
    for _ in 0..200 {
        grid.linefeed();
    }
    assert!(grid.scrollback_evicted() > 0, "at-capacity scrolling evicted rows");
    assert_eq!(grid.budget_trimmed_rows(), 0);
    grid.clear_scrollback();
    assert_eq!(grid.budget_trimmed_rows(), 0, "a clear is not a budget trim");
    for _ in 0..100 {
        grid.linefeed();
    }
    let before = grid.scrollback_len();
    let evicted = grid.scrollback_evicted();
    grid.trim_scrollback_to_reported_budget(0);
    assert_eq!(grid.scrollback_len(), 0);
    assert_eq!(grid.budget_trimmed_rows(), before as u64);
    assert_eq!(grid.scrollback_evicted() - evicted, before as u64);
    assert_eq!(grid.budget_trimmed_at_clear(), 0);
    grid.clear_scrollback();
    assert_eq!(
        grid.budget_trimmed_at_clear(),
        before as u64,
        "a clear with no history left still marks"
    );
}

/// Byte-budget trimming moves the oldest retained row token past every row it dropped, as row-limit
/// eviction and clearing history do, so a reader holding a row token sees the loss.
#[test]
fn byte_budget_trimming_advances_the_oldest_row_token() {
    let mut grid = Grid::new(10, 3);
    grid.set_scrollback_limit(1_000);
    for _ in 0..50 {
        grid.linefeed();
    }
    let oldest_before = grid.row_token(0).line;
    let dropped = grid.scrollback_len() as u64;
    grid.trim_scrollback_to_reported_budget(0);
    assert_eq!(grid.row_token(0).line, oldest_before + dropped);
    let oldest_after_trim = grid.row_token(0).line;
    for _ in 0..20 {
        grid.linefeed();
    }
    grid.clear_scrollback();
    assert!(grid.row_token(0).line > oldest_after_trim, "clearing history moves it too");
}
