use super::*;

/// Search segments share cold rows and charge their handles independently of viewport height.
/// A rejected continuation cannot touch another row after a write, resize or grid replacement.
#[test]
fn history_search_segments_are_bounded_shared_and_revision_checked() {
    for rows in [512, 8192] {
        let mut grid = Grid::new(12, 3);
        grid.set_scrollback_limit(rows);
        for _ in 0..rows {
            grid.row_mut(0)[0].ch = 'a';
            grid.scroll_up(1);
        }
        let view = grid.freeze_view(None);
        assert_eq!(view.scrollback_len(), rows);
        let gauge = grid.view_retention();
        let before = gauge.retained_amount();
        FROZEN_ROW_VISITS.set(0);
        let segment = grid.freeze_search_rows(&view, 0, rows).unwrap();
        assert_eq!(segment.len(), 64);
        assert_eq!(FROZEN_ROW_VISITS.get(), 64);
        assert!(std::ptr::eq(segment.row(0), grid.row_at_abs(0).unwrap()));
        assert_eq!(gauge.retained_amount().items, before.items);
        assert_eq!(gauge.retained_amount().bytes - before.bytes, 64 * size_of::<Arc<SharedLine>>());
        // A cursor move invalidates the revision without displacing a separate live row
        // still pinned by the viewport. Clearing history below displaces the loan itself.
        grid.goto(1, 1);
        assert!(grid.freeze_search_rows(&view, 64, rows).is_none());
        let mut other = Grid::new(12, 3);
        assert!(other.freeze_search_rows(&view, 0, 1).is_none());
        assert_eq!(FROZEN_ROW_VISITS.get(), 64);
        grid.clear_scrollback();
        assert_eq!(segment.row(0)[0].ch, 'a');
        assert!(gauge.retained_amount().bytes > before.bytes + 64 * size_of::<Arc<SharedLine>>());
        drop(segment);
        assert_eq!(gauge.retained_amount(), before);
    }
}

/// The first capture promotes every row. A second view needs only one reference and
/// two words per slot; preflight, the added charge and its release must agree.
#[cfg(target_pointer_width = "64")]
#[test]
fn view_slot_second_capture_costs_24_bytes_per_row() {
    for rows in [1, 24, 128, 512] {
        let mut grid = Grid::new(8, rows);
        let receipt = grid.view_retention();
        let baseline = receipt.retained_amount();
        let first = grid.freeze_view(None);
        let promoted = grid.retained_amount();
        let held = receipt.retained_amount();
        let preflight = grid.view_allocation_bytes(None);
        assert_eq!(receipt.retained_amount(), held);
        let second = grid.freeze_view(None);
        let both = receipt.retained_amount();
        assert_eq!(grid.retained_amount(), promoted);
        assert_eq!(both.items, 0);
        assert_eq!(both.bytes - held.bytes, preflight);
        drop(first);
        assert_eq!(receipt.retained_amount(), held);
        drop(second);
        assert_eq!(receipt.retained_amount(), baseline);
        assert_eq!(preflight, 24 * usize::from(rows), "height {rows}");
    }
}

/// Clearing dirt changes neither endpoint of the displayed content clock nor the
/// full-width last-write stamps. A stale acknowledgement cannot clear a later write.
#[test]
fn view_slot_content_extremes_are_independent_of_live_dirt() {
    let mut grid = Grid::new(4, 2);
    grid.content_seq = MAX_LINE_CONTENT_SEQ;
    grid.dirty_generation = u64::MAX - 2;
    grid.mark_row(0);
    grid.row_mut(1)[0].ch = 'x';
    let dirty = grid.freeze_view(None);
    grid.clear_dirty_through(u64::MAX - 1);
    assert!(grid.dirty_rows().eq([1]));
    grid.clear_dirty();
    let clean = grid.freeze_view(None);
    for (view, expected) in [(&dirty, true), (&clean, false)] {
        assert_eq!(view.content_seq(), MAX_LINE_CONTENT_SEQ);
        assert_eq!(view.row_content_seq_at_abs(0), Some(0));
        assert_eq!(view.row_content_seq_at_abs(1), Some(MAX_LINE_CONTENT_SEQ));
        assert_eq!(view.dirty_generation(), u64::MAX);
        assert_eq!(view.slot_dirty_stamp(0), Some(u64::MAX - 1));
        assert_eq!(view.slot_dirty_stamp(1), Some(u64::MAX));
        assert_eq!(view.is_row_dirty(0), expected);
        assert_eq!(view.is_row_dirty(1), expected);
        assert!(!view.is_row_dirty(2));
        assert_eq!(view.slot_dirty_stamp(2), None);
    }
    assert!(dirty.dirty_rows().eq([0, 1]));
    assert!(clean.dirty_rows().next().is_none());
}

/// The same wrapped donor carries its own stamp in history but the receiving slot's
/// stamp on screen. Live row 3 is offscreen; displayed slot 1 maps to clean live row 0.
#[test]
fn view_slot_pinned_history_and_live_damage_keep_separate_indices() {
    let mut donor = Grid::new(4, 2);
    donor.content_seq = MAX_LINE_CONTENT_SEQ;
    for glyph in "abcd界".chars() {
        donor.put_char(glyph, Color::Default, Color::Default, CellFlags::empty());
    }
    let wrapped = donor.row(1);
    assert!(wrapped.soft_wrapped_from_previous());
    let mut grid = Grid::new(4, 4);
    *grid.row_mut(1) = wrapped.clone();
    *grid.row_mut(2) = wrapped.clone();
    let local = grid.content_seq();
    grid.scroll_up(2);
    grid.clear_dirty();
    grid.mark_row(1);
    grid.mark_row(3);
    let stamps = grid.dirty_stamps.clone();
    let receipt = grid.view_retention();
    let baseline = receipt.retained_amount();
    let view = grid.freeze_view(Some(1));
    assert!(view.matches_grid(&grid));
    assert!(std::ptr::eq(view.row_at_abs(2).unwrap(), grid.row(0)));
    grid.row_mut(0)[0].ch = '語';
    grid.clear_dirty_through(view.dirty_generation());
    assert!(grid.dirty_rows().eq([0]));
    assert!(!view.matches_grid(&grid));
    assert!(!std::ptr::eq(view.row_at_abs(2).unwrap(), grid.row(0)));
    grid.resize(8, 2);
    drop(grid);

    assert_eq!((view.view_top_abs(), view.scrollback_len()), (1, 2));
    assert_eq!(view.row_at_abs(1), Some(wrapped));
    assert_eq!(view.row_at_abs(2), Some(wrapped));
    assert_eq!(view.row_content_seq_at_abs(1), Some(MAX_LINE_CONTENT_SEQ));
    assert_eq!(view.row_content_seq_at_abs(2), Some(local));
    assert_eq!(view.row_content_seq_at_abs(3), Some(0));
    assert_eq!(view.row_content_seq_at_abs(5), None);
    assert!(view.dirty_rows().eq([1, 3]));
    assert!(!view.is_row_dirty(0));
    assert!(view.is_row_dirty(3));
    assert_eq!(view.slot_dirty_stamp(0), None);
    for slot in 1..4 {
        assert_eq!(view.slot_dirty_stamp(slot), Some(stamps[usize::from(slot - 1)]));
    }
    assert!(receipt.retained_amount().bytes > baseline.bytes);
    drop(view);
    assert_eq!(receipt.retained_amount(), baseline);
}

/// A resize between loans invalidates the old geometry before another row is promoted.
/// The already lent rows keep their original width while fresh loans see the resized grid.
#[test]
fn history_search_resized_grid_rejects_a_second_loan_before_row_access() {
    let mut grid = Grid::new(12, 3);
    for _ in 0..160 {
        grid.scroll_up(1);
    }
    let original = grid.freeze_view(None);
    let segment = grid.freeze_search_rows(&original, 0, 160).unwrap();
    assert_eq!(segment.len(), 64);
    let width = segment.row(0).len();
    grid.resize(8, 4);
    assert_ne!(original.size_generation(), grid.size_generation());
    FROZEN_ROW_VISITS.set(0);
    assert!(grid.freeze_search_rows(&original, 64, 128).is_none());
    assert_eq!(FROZEN_ROW_VISITS.get(), 0);
    assert_eq!(segment.row(0).len(), width);
    let fresh = grid.freeze_view(None);
    assert_eq!((fresh.cols(), fresh.rows()), (8, 4));
    assert!(grid.freeze_search_rows(&fresh, 64, 128).is_some());
}

/// A display publication can pack only the live rows it actually shows. A raw pin
/// prevents conversion; a styled blank, link, wide pair or combining mark is not plain.
#[test]
fn stream_snapshot_packing_respects_ownership_visibility_and_styles() {
    let mut grid = Grid::new(120, 8);
    grid.scroll_up(1);
    for row in 0..grid.rows {
        grid.row_mut(row)[0].ch = 'a';
    }
    grid.row_mut(1)[119].bg = Color::Indexed(3);
    grid.row_mut(2)[0].set_hyperlink(Some(HyperlinkId(7)));
    grid.row_mut(3)[0].set_extras(Some("\u{301}".into()));
    grid.row_mut(4)[0].flags.insert(CellFlags::PROMPT_INPUT);
    grid.goto(5, 0);
    grid.put_char('界', Color::Default, Color::Default, CellFlags::empty());
    grid.row_mut(6)[0].set_underline_color(Some(Color::Indexed(4)));
    let raw = grid.freeze_view(None);
    let pinned = grid.freeze_display_view(None);
    for index in 1..=8 {
        assert!(std::ptr::eq(raw.row_at_abs(index).unwrap(), pinned.row_at_abs(index).unwrap()));
        assert!(raw.row_at_abs(index).unwrap().storage().is_flat());
    }
    drop((raw, pinned));
    let original = grid.rows_iter().cloned().collect::<Vec<_>>();
    let stamps = grid.row_content_seq.clone();
    let dirty = grid.dirty_stamps.clone();
    let view = grid.freeze_display_view(Some(0));
    assert!(view.matches_grid(&grid));
    assert_eq!(grid.row_content_seq, stamps);
    assert_eq!(grid.dirty_stamps, dirty);
    assert!(grid.rows_iter().eq(&original));
    assert!(matches!(grid.row(0).storage(), crate::line::LineStorage::Packed { .. }));
    assert!(grid.rows_iter().skip(1).all(|row| row.storage().is_flat()));
    grid.enter_alt_screen();
    grid.row_mut(0)[0].ch = 'z';
    let alternate = grid.freeze_display_view(None);
    assert!(alternate.row_at_abs(0).unwrap().storage().is_flat());
    assert_eq!(view.row_at_abs(1).unwrap()[0].ch, 'a');
}

/// A viewport reports whether its last line goes on below, and a small search lends the displayed
/// rows as well when a wrapped line crosses either edge, so that line can be read whole.
#[test]
fn a_view_and_a_small_search_expose_lines_that_cross_the_viewport() {
    let mut grid = Grid::new(4, 3);
    grid.set_scrollback_limit(16);
    for character in "aaaabbbbcccc".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    for _ in 0..4 {
        grid.carriage_return();
        grid.linefeed();
    }
    assert_eq!(grid.scrollback_len(), 4);
    let mut lent = |top: u64| {
        let below = grid.freeze_view(Some(top)).continues_below();
        let small = grid.freeze_small_search(top).unwrap();
        let ranges: Vec<_> =
            small.parts().1.iter().map(|rows| (rows.first(), rows.len())).collect();
        (below, ranges)
    };
    assert_eq!(lent(0), (false, vec![(3, 4)]));
    assert_eq!(lent(1), (false, vec![(0, 7)]), "the line starts above the view");
    assert_eq!(lent(3), (false, vec![(0, 3), (6, 1)]));
    grid.resize(4, 2);
    for character in "aaaabbbbcccc".chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
    let top = grid.scrollback_len() as u64 - 1;
    assert!(grid.freeze_view(Some(top)).continues_below(), "the line goes on below the view");
    let rows = grid.scrollback_len() + usize::from(grid.rows);
    assert_eq!(grid.freeze_small_search(top).unwrap().parts().1[0].len(), rows);
}
