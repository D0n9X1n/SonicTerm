//! Pins the frame-source and acknowledgement-receipt contract: a borrowed source lends its panes
//! once, and a receipt clears only the rows it names, and only from the grid it was taken from.

use sonicterm_grid::grid::{Grid, RowSet};
use sonicterm_types::cell::{CellFlags, Color};

use super::*;

/// The grid's dirty rows, in order.
fn dirty(grid: &Grid) -> Vec<usize> {
    grid.dirty_rows().collect()
}

#[test]
fn a_borrowed_source_lends_its_panes_once_and_returns_the_closures_result() {
    // Lending hands the caller's slice to the closure, whose result comes back unchanged.
    let mut panes: [PaneRender<'_>; 0] = [];
    let lent = BorrowedSource(&mut panes).lend(|lent| lent.len() + 7);
    assert_eq!(lent, 7);
}

// Inlining common row selections must not enlarge the per-pane receipt or its row field.
#[cfg(target_pointer_width = "64")]
#[test]
fn row_mask_keeps_receipts_compact() {
    assert!(std::mem::size_of::<AckRows>() <= 24);
    assert!(std::mem::size_of::<AckReceipt>() <= 80);
}

// A high bit must not shift lower rows or clear a write newer than the captured generation.
// Keep an unselected dirty neighbour and an out-of-range bit in the same receipt.
#[test]
fn row_mask_receipts_clear_only_selected_rows_through_the_captured_generation() {
    for (selected, remaining, after_refresh) in [
        (vec![63, 64, 127], vec![126, 127, 128, 129], vec![126, 128, 129]),
        (vec![63, 64, 127, 128, 129, 65534], vec![126, 127, 128], vec![126]),
    ] {
        let mut grid = Grid::new(4, 131);
        grid.clear_dirty();
        for row in [63, 64, 126, 127, 128, 129] {
            grid.row_mut(row)[0].ch = 'a';
        }
        let rows = AckRows::Rows(selected.into_iter().collect());
        let receipt = AckReceipt::of(0, 7, &grid, rows);
        for row in [127, 128] {
            grid.row_mut(row)[0].ch = 'b';
        }
        let generation = grid.dirty_generation();
        assert!(!receipt.matches(&grid));
        assert!(receipt.try_apply(&mut grid));
        assert_eq!(dirty(&grid), remaining);
        assert_eq!(grid.dirty_generation(), generation);
        // A fresh receipt for the same selection can now clear the edited boundary rows.
        let current = AckReceipt::of(0, 7, &grid, receipt.rows);
        assert!(current.try_apply(&mut grid));
        assert_eq!(dirty(&grid), after_refresh);
    }
}

#[test]
fn a_receipt_records_the_grids_identities_when_it_is_taken() {
    // Every identity is read from the grid as it is at assembly, with the pane's place and id.
    let grid = Grid::new(4, 3);
    let receipt = AckReceipt::of(2, 9, &grid, AckRows::All);
    assert_eq!((receipt.index, receipt.pane_id), (2, 9));
    assert_eq!(receipt.revision, grid.revision());
    assert_eq!(receipt.dirty_generation, grid.dirty_generation());
    assert_eq!(receipt.size_generation, grid.size_generation());
    assert_eq!(receipt.screen_epoch, grid.screen_epoch());
    assert!(receipt.matches(&grid));
}

#[test]
fn a_matching_receipt_clears_exactly_its_rows_or_every_row() {
    // A row receipt clears the rows it names and keeps the others; an all-rows receipt clears
    // every row. A fresh grid starts fully dirty.
    let mut grid = Grid::new(4, 3);
    assert_eq!(dirty(&grid), vec![0, 1, 2]);
    let mut rows = RowSet::new();
    rows.insert(1);
    assert!(AckReceipt::of(0, 1, &grid, AckRows::Rows(rows)).try_apply(&mut grid));
    assert_eq!(dirty(&grid), vec![0, 2]);
    assert!(AckReceipt::of(0, 1, &grid, AckRows::All).try_apply(&mut grid));
    assert!(dirty(&grid).is_empty());
}

#[test]
fn a_receipt_clears_the_rows_it_drew_and_keeps_rows_written_after_assembly() {
    // Output after assembly dirties one row: the receipt still applies, clearing the rows the
    // frame drew and keeping that row. A later whole-grid mark keeps every row.
    // Moving the cursor marks the rows it leaves and enters, so the frame is assembled after it.
    let mut grid = Grid::new(4, 3);
    grid.goto(1, 0);
    let receipt = AckReceipt::of(0, 1, &grid, AckRows::All);
    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
    assert!(!receipt.matches(&grid), "the grid moved on");
    assert!(receipt.try_apply(&mut grid));
    assert_eq!(dirty(&grid), vec![1]);
    let receipt = AckReceipt::of(0, 1, &grid, AckRows::All);
    grid.mark_all_dirty();
    assert!(receipt.try_apply(&mut grid));
    assert_eq!(dirty(&grid), vec![0, 1, 2]);
}

#[test]
fn a_receipt_from_another_size_or_screen_clears_nothing() {
    // A resize or a screen switch renumbers the rows, so the receipt does not apply at all.
    let mut grid = Grid::new(4, 3);
    let receipt = AckReceipt::of(0, 1, &grid, AckRows::All);
    grid.resize(5, 3);
    grid.clear_dirty();
    grid.goto(0, 0);
    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
    assert!(!receipt.same_structure(&grid));
    assert!(!receipt.try_apply(&mut grid));
    assert_eq!(dirty(&grid), vec![0]);
    let mut alternate = Grid::new(4, 3);
    let receipt = AckReceipt::of(0, 1, &alternate, AckRows::All);
    alternate.enter_alt_screen();
    assert!(!receipt.try_apply(&mut alternate));
    assert_eq!(dirty(&alternate), vec![0, 1, 2]);
}

#[test]
fn only_untagged_and_anchored_kitty_images_draw_at_their_anchor() {
    // Uploads and virtual placements are never drawn at row/col; virtual ones draw through placeholders.
    let image = |show: Option<KittyShow>| InlineImage {
        scroll_mark: 0,
        id: 1,
        row: 0,
        col: 0,
        width: 1,
        height: 1,
        bgra: std::sync::Arc::from(vec![0u8; 4]),
        kitty: show.map(|show| KittyTag {
            image_number: 0,
            image_id: 1,
            placement_id: 0,
            show,
            source_px: (1, 1),
            source_rect: [0, 0, 1, 1],
        }),
    };
    assert!(image(None).draws_at_anchor());
    assert!(image(Some(KittyShow::Anchored { cols: 0, rows: 0 })).draws_at_anchor());
    assert!(!image(Some(KittyShow::Upload)).draws_at_anchor());
    assert!(!image(Some(KittyShow::Virtual { cols: 1, rows: 1 })).draws_at_anchor());
}

/// No request draws the configured shape; each request names its own shape whatever the config
/// says, and a steady and a blinking request of one shape draw the same shape.
#[test]
fn cursor_style_resolves_requests_against_the_configured_shape() {
    use sonicterm_cfg::config::CursorShape;
    use sonicterm_types::{CursorRequest, CursorRequestShape};
    assert_eq!(CursorStyle::from_request(None), CursorStyle::Configured);
    assert_eq!(CursorStyle::Configured.shape_or(CursorShape::Bar), CursorShape::Bar);
    for (shape, expected) in [
        (CursorRequestShape::Block, CursorShape::Block),
        (CursorRequestShape::Underline, CursorShape::Underline),
        (CursorRequestShape::Bar, CursorShape::Bar),
    ] {
        for steady in [true, false] {
            let style = CursorStyle::from_request(Some(CursorRequest { shape, steady }));
            assert_ne!(style, CursorStyle::Configured);
            assert_eq!(style.shape_or(CursorShape::Underline), expected, "{style:?}");
        }
    }
}

/// Even identical counters on a newly created grid cannot authorize an old frame's receipt.
#[test]
fn receipts_reject_another_grid_incarnation() {
    let grid = Grid::new(8, 4);
    let receipt = AckReceipt::of(0, 7, &grid, AckRows::All);
    let mut replacement = Grid::new(8, 4);
    assert!(!receipt.matches(&replacement));
    assert!(!receipt.try_apply(&mut replacement));
    assert_eq!(dirty(&replacement), [0, 1, 2, 3]);
}

/// The legacy adapter lends shared cells, media and colors. Freezing pins the displayed history
/// and the receipt's generation even if the producer edits the live buffer during assembly.
#[test]
fn frozen_and_live_lends_share_displayed_rows_and_snapshot_receipt_generation() {
    use crate::{FramePane, GridRead, SnapshotSource};
    let mut grid = Grid::new(8, 3);
    grid.put_char('中', Color::Default, Color::Default, CellFlags::empty());
    grid.scroll_up(1);
    grid.mark_all_dirty();
    let frozen = grid.freeze_view(Some(0));
    let colors = sonicterm_types::ColorOverrides::default();
    let images = Arc::new(vec![InlineImage {
        id: 17,
        row: 0,
        col: 1,
        scroll_mark: 0,
        width: 1,
        height: 1,
        bgra: Arc::from([0u8; 4]),
        kitty: None,
    }]);
    let mut panes = [PaneRender {
        id: 7,
        rect_px: PixelRect { x: 4, y: 8, w: 80, h: 60 },
        grid: &mut grid,
        viewport_top_abs: Some(0),
        is_active: true,
        cursor_style: CursorStyle::BarSteady,
        is_broadcast_participant: true,
        scrollbar_alpha: 0.5,
        inline_images: images.clone(),
        inline_media_revision: 9,
        colors: Some(&colors),
    }];
    let captured = GridRead::Frozen(&frozen);
    let snapshot = BorrowedSource(&mut panes).lend(|legacy| {
        let pane = FramePane::from(&legacy[0]);
        assert!(std::ptr::eq(pane.colors.unwrap(), &colors));
        assert!(Arc::ptr_eq(&pane.inline_images, &images));
        assert_eq!(pane.grid.identity(), captured.identity());
        assert_eq!(pane.grid.cursor(), captured.cursor());
        // Live callers have no presentation ledger; they still see every dirty live bit.
        assert!(pane.live_damage.is_none());
        assert_eq!(pane.dirty_live_rows(), [0, 1, 2]);
        assert_eq!(
            pane.grid.dirty_rows().collect::<Vec<_>>(),
            captured.dirty_rows().collect::<Vec<_>>()
        );
        for absolute in 0..3 {
            assert!(std::ptr::eq(
                pane.grid.row_at_abs(absolute).unwrap(),
                captured.row_at_abs(absolute).unwrap()
            ));
            assert_eq!(
                pane.grid.row_content_seq_at_abs(absolute),
                captured.row_content_seq_at_abs(absolute)
            );
        }
        assert!(captured.row_at_abs(0).unwrap()[1].flags.contains(CellFlags::WIDE_CONT));
        assert!(captured.row_at_abs(3).is_none());
        (pane.rect_px, pane.cursor_style, pane.inline_media_revision)
    });
    // Only two live rows are displayed. Even an empty mask must override frozen grid dirt.
    let damage: RowSet = [0, 1].into_iter().collect();
    let mut read = [FramePane {
        id: 7,
        rect_px: snapshot.0,
        grid: captured,
        live_damage: Some(&damage),
        viewport_top_abs: Some(0),
        is_active: true,
        cursor_style: snapshot.1,
        is_broadcast_participant: true,
        scrollbar_alpha: 0.5,
        inline_images: images,
        inline_media_revision: snapshot.2,
        colors: Some(&colors),
    }];
    let receipt = SnapshotSource::lend(read.as_slice(), |lent| {
        grid.row_mut(1)[0].ch = 'X';
        assert_eq!(lent[0].dirty_live_rows(), [0, 1]);
        AckReceipt::from_read(
            0,
            lent[0].id,
            lent[0].grid,
            AckRows::Rows([0, 1].into_iter().collect()),
        )
    });
    let clean = RowSet::new();
    read[0].live_damage = Some(&clean);
    assert!(read[0].dirty_live_rows().is_empty());
    assert_eq!(read[0].grid.dirty_rows().count(), 3);
    assert_eq!(receipt.dirty_generation, frozen.dirty_generation());
    assert!(receipt.try_apply(&mut grid));
    assert_eq!(dirty(&grid), [1, 2]);
}

/// A pinned history row must keep its image offset and eviction baseline when the worker
/// scrolls again or switches screens. A later follow-tail request cannot retarget that view.
#[test]
fn frozen_view_keeps_the_displayed_history_and_screen_coordinates() {
    let mut grid = Grid::new(8, 3);
    grid.set_scrollback_limit(1);
    grid.row_mut(1)[0].ch = 'p';
    grid.scroll_up(2);
    let view = grid.freeze_view(Some(0));
    let pinned = GridRead::Frozen(&view);
    for read in [GridRead::Live(&grid), pinned] {
        assert_eq!(read.viewport_top_abs(Some(0)), Some(0));
        assert_eq!(read.scrollback_evicted(), 1);
        assert_eq!(read.lines_scrolled(), 2);
        assert!(!read.is_alt());
        assert_eq!(read.row_at_abs(0).unwrap()[0].ch, 'p');
    }
    grid.scroll_up(1);
    let live = GridRead::Live(&grid);
    assert_eq!(live.viewport_top_abs(None), None);
    assert_eq!(live.scrollback_evicted(), 2);
    assert_eq!(live.lines_scrolled(), 3);
    assert_ne!(live.row_at_abs(0).unwrap()[0].ch, 'p');
    grid.enter_alt_screen();
    let alternate = grid.freeze_view(None);
    for read in [GridRead::Live(&grid), GridRead::Frozen(&alternate)] {
        assert!(read.is_alt());
        assert_eq!(read.viewport_top_abs(None), None);
        assert_ne!(read.screen_epoch(), pinned.screen_epoch());
    }
    assert_eq!(pinned.viewport_top_abs(None), Some(0));
    assert_eq!(pinned.scrollback_evicted(), 1);
    assert_eq!(pinned.lines_scrolled(), 2);
    assert!(!pinned.is_alt());
    assert_eq!(pinned.row_at_abs(0).unwrap()[0].ch, 'p');
}

/// A donor row can disable selection reuse without changing the receiving grid's incarnation.
/// Both forms of the receipt may clear the one displayed live row, never another grid's dirt.
#[test]
fn donor_history_preserves_live_and_frozen_receipt_identity() {
    let mut donor = Grid::new(16, 2);
    for _ in 0..32 {
        donor.row_mut(0)[0].ch = 'd';
    }
    for frozen in [false, true] {
        let mut grid = Grid::new(16, 2);
        *grid.row_mut(0) = donor.row(0).clone();
        grid.scroll_up(1);
        let view = grid.freeze_view(Some(0));
        assert!(view.row_content_seq_at_abs(0).unwrap() > view.content_seq());
        assert_eq!(grid.selection_content_key(), None);
        assert_ne!(view.identity(), 0);
        assert_eq!(GridRead::Live(&grid).identity(), view.identity());
        let rows = AckRows::Rows([0].into_iter().collect());
        let live = AckReceipt::of(0, 7, &grid, rows.clone());
        let snapshot = AckReceipt::from_read(0, 7, GridRead::Frozen(&view), rows);
        assert_eq!(live, snapshot);
        let receipt = if frozen { snapshot } else { live };
        let mut replacement = Grid::new(16, 2);
        assert!(!receipt.try_apply(&mut replacement));
        assert_eq!(dirty(&replacement), [0, 1]);
        assert!(receipt.matches(&grid));
        assert!(receipt.try_apply(&mut grid));
        assert_eq!(dirty(&grid), [1]);
    }
}

/// A missing incarnation never authorizes clearing even when all generations match.
#[test]
fn zero_grid_identity_cannot_acknowledge_rows() {
    let mut grid = Grid::new(16, 2);
    let receipt = AckReceipt { grid_identity: 0, ..AckReceipt::of(0, 7, &grid, AckRows::All) };
    assert!(!receipt.matches(&grid));
    assert!(!receipt.try_apply(&mut grid));
    assert_eq!(dirty(&grid), [0, 1]);
}
