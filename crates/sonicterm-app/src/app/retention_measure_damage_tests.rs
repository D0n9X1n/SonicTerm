//! The UI's last presented row slice is separate from frozen view slots and producer clearance.

use super::super::retention_tests::{app_with_private_pools, App, Arc};
use super::*;
use crate::app::{
    frame_damage::ReceiptCoverage,
    redraw::{FrameSettlement, RedrawCause},
    viewport_anchor::ViewportBaseline,
};
use sonicterm_render_model::{AckReceipt, AckRows, GridRead};

// A full screen of history lets the same pane present any live prefix without resizing.
fn fixture(rows: u16) -> (App, u64) {
    let mut app = app_with_private_pools();
    let pane_id = app.__test_seed_tab("damage");
    app.reconcile_pane_owners();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    {
        let mut parser = pane.parser.try_lock().unwrap();
        parser.resize(8, rows);
        parser.grid_mut().scroll_up(rows);
    }
    pane.display_resized();
    assert!(pane.adopt_display_view());
    let grid = &pane.display_view().unwrap().payload.grid;
    assert_eq!((grid.rows(), grid.scrollback_len()), (rows, usize::from(rows)));
    (app, pane_id)
}

// Use the pane's own ledger and committed request, not a parallel test ledger. Drain the
// producer's ceilings before sampling so they cannot explain any retained byte delta.
fn settle(app: &mut App, pane_id: u64, outcome: FrameSettlement, rows: AckRows) -> ReceiptCoverage {
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let view = Arc::clone(pane.display_view().unwrap());
    let ticket = pane.display.damage.begin(0, pane_id, &view).unwrap();
    let receipt = AckReceipt::from_read(0, pane_id, GridRead::Frozen(&view.payload.grid), rows);
    let coverage = pane.publication.settle_damage(
        0,
        pane_id,
        &mut pane.display.damage,
        ticket,
        outcome,
        receipt,
    );
    let grid = &view.payload.grid;
    let live = grid.view_top_abs() + u64::from(grid.rows()) > grid.scrollback_len() as u64;
    assert_eq!(
        pane.publication.has_pending_clearance(),
        live && outcome == FrameSettlement::Presented
    );
    pane.service_local_clearance(pane_id);
    assert!(!pane.publication.has_pending_clearance());
    coverage
}

// Price the real boxed slice, including unacknowledged slots, independently of measure_pane.
// Repeated owner samples must replace the charge, not accumulate it or count extra rows.
fn check_charge(app: &mut App, pane_id: u64, expected_rows: Option<usize>) -> usize {
    let pane = app.registry.pane(pane_id).unwrap();
    let baseline = pane.display.damage.presented_layout_for_test();
    assert_eq!(baseline.map(|(rows, _)| rows), expected_rows);
    let bytes = baseline.map_or(0, |(_, bytes)| bytes);
    assert_eq!(bytes > 0, expected_rows.is_some_and(|rows| rows > 0));
    let (regions, views) = {
        let parser = pane.parser.try_lock().unwrap();
        let grid = parser.grid();
        (grid.retained_amount_by_region(), grid.view_retention().retained_amount())
    };
    let expected = ResourceAmount {
        bytes: regions.visible.bytes + views.bytes + bytes,
        items: regions.visible.items,
    };
    let measured = measure_pane(pane).unwrap();
    assert_eq!(measured.grid_history, regions.history);
    assert_eq!(measured.grid_alternate, regions.alternate);
    let owner = pane.owner.as_ref().unwrap().id();
    for _ in 0..2 {
        app.__test_charge_pane_owners();
        let ledger = app.governor.snapshot(owner).unwrap();
        let charged = ResourceAmount {
            bytes: ledger.owner_class_bytes[ResourceClass::GridVisible],
            items: ledger.owner_class_items[ResourceClass::GridVisible],
        };
        assert_eq!((measured.grid_visible, charged), (expected, expected));
    }
    bytes
}

/// Even a receipt for just one row allocates the entire live baseline. Completing it and
/// presenting the same publication again must not multiply the owner charge.
#[test]
fn damage_charge_counts_one_live_baseline_including_holes() {
    for rows in [4, 128, 256, 512] {
        let (mut app, pane_id) = fixture(rows);
        check_charge(&mut app, pane_id, None);
        let first = AckRows::Rows([0].into_iter().collect());
        assert_eq!(
            settle(&mut app, pane_id, FrameSettlement::Presented, first),
            ReceiptCoverage::Partial
        );
        let length = Some(usize::from(rows));
        let bytes = check_charge(&mut app, pane_id, length);
        for _ in 0..2 {
            assert!(matches!(
                settle(&mut app, pane_id, FrameSettlement::Presented, AckRows::All),
                ReceiptCoverage::Complete { .. }
            ));
            assert_eq!(check_charge(&mut app, pane_id, length), bytes);
        }
    }
}

/// A stale receipt and a retry cannot create or replace a baseline. After repinning, the
/// retained length describes the last presentation, not the current freeze or grid height.
#[test]
fn damage_charge_follows_presented_live_prefix_not_pending_viewport() {
    let (mut app, pane_id) = fixture(4);
    let retry = FrameSettlement::Retry(RedrawCause::AtlasRetry);
    let mut previous = None;
    for live in [0, 2, 4, 0] {
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let old = Arc::clone(pane.display_view().unwrap());
        let ticket = pane.display.damage.begin(0, pane_id, &old).unwrap();
        let drawn =
            AckReceipt::from_read(0, pane_id, GridRead::Frozen(&old.payload.grid), AckRows::All);
        let at = ViewportBaseline::of(pane.parser.try_lock().unwrap().grid());
        pane.set_viewport_top_at(at, (live < 4).then_some(live as u64));
        let grid = &pane.display_view().unwrap().payload.grid;
        assert_eq!(grid.view_top_abs(), live as u64);
        assert_eq!(
            pane.publication.settle_damage(
                0,
                pane_id,
                &mut pane.display.damage,
                ticket,
                FrameSettlement::Presented,
                drawn,
            ),
            ReceiptCoverage::Rejected
        );
        assert!(!pane.publication.has_pending_clearance());
        drop(old);
        check_charge(&mut app, pane_id, previous);
        assert_eq!(settle(&mut app, pane_id, retry, AckRows::All), ReceiptCoverage::Rejected);
        check_charge(&mut app, pane_id, previous);
        let coverage = settle(&mut app, pane_id, FrameSettlement::Presented, AckRows::All);
        if live == 4 {
            assert!(matches!(coverage, ReceiptCoverage::Complete { .. }));
        } else {
            assert_eq!(coverage, ReceiptCoverage::Partial);
        }
        previous = Some(live);
        check_charge(&mut app, pane_id, previous);
    }
}

/// Hide, transfer and close discard UI damage even while a frame still owns the frozen
/// slots. Dropping that lease releases only its slots, not another damage baseline.
#[test]
fn damage_charge_releases_baseline_independently_of_frozen_lease() {
    for release in [PaneState::hide_display, PaneState::detach_display, PaneState::retire_display] {
        let (mut app, pane_id) = fixture(4);
        assert!(matches!(
            settle(&mut app, pane_id, FrameSettlement::Presented, AckRows::All),
            ReceiptCoverage::Complete { .. }
        ));
        app.__test_charge_pane_owners();
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let lease = Arc::clone(pane.display_view().unwrap());
        let (rows, bytes) = pane.display.damage.presented_layout_for_test().unwrap();
        assert!(rows == 4 && bytes > 0);
        let retention = pane.parser.try_lock().unwrap().grid().view_retention();
        let held = retention.retained_amount();
        release(pane);
        assert!(pane.display_view().is_none());
        assert_eq!(retention.retained_amount(), held);
        check_charge(&mut app, pane_id, None);
        drop(lease);
        assert!(retention.retained_amount().bytes < held.bytes);
        check_charge(&mut app, pane_id, None);
    }
}

/// Settle on the pane's real ledger but leave the producer's batch in the mailbox.
fn queue_clearance(app: &mut App, pane_id: u64, rows: AckRows) {
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let view = Arc::clone(pane.display_view().unwrap());
    let ticket = pane.display.damage.begin(0, pane_id, &view).unwrap();
    let receipt = AckReceipt::from_read(0, pane_id, GridRead::Frozen(&view.payload.grid), rows);
    let coverage = pane.publication.settle_damage(
        0,
        pane_id,
        &mut pane.display.damage,
        ticket,
        FrameSettlement::Presented,
        receipt,
    );
    assert_ne!(coverage, ReceiptCoverage::Rejected);
    assert!(pane.publication.has_pending_clearance());
}

/// Count retained slots by the screen height at allocation, not by current height, set bits,
/// or UI baseline length. A detached batch is not visible through has_pending_clearance.
fn check_clearance(app: &mut App, pane_id: u64, heights: &[usize]) {
    let pane = app.registry.pane(pane_id).unwrap();
    let parser = pane.parser.try_lock().unwrap();
    let regions = parser.grid().retained_amount_by_region();
    let views = parser.grid().view_retention().retained_amount();
    drop(parser);
    let presented = pane.display.damage.presented_layout_for_test().map_or(0, |(_, bytes)| bytes);
    let ceilings = heights.iter().sum::<usize>() * std::mem::size_of::<Option<u64>>();
    let expected = ResourceAmount {
        bytes: regions.visible.bytes + views.bytes + presented + ceilings,
        items: regions.visible.items,
    };
    let measured = measure_pane(pane).unwrap();
    assert_eq!(measured.grid_history, regions.history);
    assert_eq!(measured.grid_alternate, regions.alternate);
    let owner = pane.owner.as_ref().unwrap().id();
    for _ in 0..2 {
        app.__test_charge_pane_owners();
        let ledger = app.governor.snapshot(owner).unwrap();
        let charged = ResourceAmount {
            bytes: ledger.owner_class_bytes[ResourceClass::GridVisible],
            items: ledger.owner_class_items[ResourceClass::GridVisible],
        };
        assert_eq!((measured.grid_visible, charged), (expected, expected), "heights={heights:?}");
    }
}

/// A sparse first receipt allocates every ceiling. Repeated and disjoint receipts coalesce;
/// the consumer retires only covered rows and a later write keeps its dirty bit.
#[test]
fn clearance_charge_counts_one_coalesced_slice_through_worker_apply() {
    for height in [4, 65, 512] {
        let (mut app, pane_id) = fixture(height);
        let rows = usize::from(height);
        check_clearance(&mut app, pane_id, &[]);
        for row in [0, 0, 1, rows - 1] {
            queue_clearance(&mut app, pane_id, AckRows::Rows([row].into_iter().collect()));
            check_clearance(&mut app, pane_id, &[rows]);
        }
        let pane = app.registry.pane(pane_id).unwrap();
        let mut producer = pane.view_producer.try_recv().unwrap();
        let parser = Arc::clone(&pane.parser);
        parser.lock().grid_mut().row_mut(0)[0].ch = 'x';
        let taken = producer.take_clearance().unwrap();
        assert!(!pane.publication.has_pending_clearance());
        check_clearance(&mut app, pane_id, &[rows]);
        taken.apply(pane_id, parser.lock().grid_mut());
        assert!(parser.lock().grid().dirty_rows().eq(std::iter::once(0).chain(2..rows - 1)));
        check_clearance(&mut app, pane_id, &[]);
        app.registry.pane(pane_id).unwrap().return_producer.try_send(producer).unwrap();
    }
}

/// A pin exposes two live rows out of 512. The presented baseline is short but the
/// clearance allocation covers the entire live grid, including all its hidden holes.
#[test]
fn clearance_charge_pinned_prefix_is_not_the_ceiling_length() {
    let (mut app, pane_id) = fixture(512);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let at = ViewportBaseline::of(pane.parser.try_lock().unwrap().grid());
    pane.set_viewport_top_at(at, Some(2));
    queue_clearance(&mut app, pane_id, AckRows::All);
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!(pane.display.damage.presented_layout_for_test().unwrap().0, 2);
    check_clearance(&mut app, pane_id, &[512]);
    app.registry.pane_mut(pane_id).unwrap().service_local_clearance(pane_id);
    check_charge(&mut app, pane_id, Some(2));
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(pane.parser.lock().grid().dirty_rows().eq(2..512));
}

/// A second settlement while the producer holds the first slice owns separate storage.
/// Dropping unused work and withdrawing queued work must each retire just their own slice.
#[test]
fn clearance_charge_overlapping_batches_release_in_either_order() {
    for withdraw_first in [false, true] {
        let (mut app, pane_id) = fixture(512);
        queue_clearance(&mut app, pane_id, AckRows::All);
        let pane = app.registry.pane(pane_id).unwrap();
        let mut producer = pane.view_producer.try_recv().unwrap();
        let taken = producer.take_clearance().unwrap();
        assert!(!pane.publication.has_pending_clearance());
        queue_clearance(&mut app, pane_id, AckRows::Rows([1].into_iter().collect()));
        check_clearance(&mut app, pane_id, &[512, 512]);
        if withdraw_first {
            app.registry.pane_mut(pane_id).unwrap().hide_display();
            assert!(!app.registry.pane(pane_id).unwrap().publication.has_pending_clearance());
            check_clearance(&mut app, pane_id, &[512]);
            drop(taken);
        } else {
            drop(taken);
            assert!(app.registry.pane(pane_id).unwrap().publication.has_pending_clearance());
            check_clearance(&mut app, pane_id, &[512]);
            app.registry.pane_mut(pane_id).unwrap().hide_display();
        }
        check_charge(&mut app, pane_id, None);
        let pane = app.registry.pane(pane_id).unwrap();
        assert_eq!(pane.parser.lock().grid().dirty_count(), 512);
        pane.return_producer.try_send(producer).unwrap();
    }
}

/// A new grid size under the same request replaces the pending authority at merge time,
/// without a demand withdrawal that would otherwise hide a leaked replacement charge.
#[test]
fn clearance_charge_resize_replaces_the_pending_authority() {
    let (mut app, pane_id) = fixture(4);
    queue_clearance(&mut app, pane_id, AckRows::All);
    for height in [512, 65, 4] {
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let request = pane.publication.requested_view().unwrap();
        pane.parser.lock().resize(8, height);
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.adopt_display_view());
        assert!(pane.publication.requested_view().unwrap().ptr_eq(&request));
        assert!(pane.publication.has_pending_clearance());
        let rows = usize::from(height);
        queue_clearance(&mut app, pane_id, AckRows::Rows([rows - 1].into_iter().collect()));
        check_clearance(&mut app, pane_id, &[rows]);
    }
    let pane = app.registry.pane_mut(pane_id).unwrap();
    pane.service_local_clearance(pane_id);
    assert!(pane.parser.lock().grid().dirty_rows().eq(0..3));
    check_charge(&mut app, pane_id, Some(4));
}

/// Revoking a display frees the publication, not the worker's detached ceiling slice.
/// Even a reissued identical key cannot authorize a stale apply after hide or owner change.
#[test]
fn clearance_charge_detached_lifetime_outlasts_display_authority() {
    for release in [PaneState::hide_display, PaneState::detach_display, PaneState::retire_display] {
        let (mut app, pane_id) = fixture(65);
        queue_clearance(&mut app, pane_id, AckRows::All);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let old = Arc::downgrade(pane.display_view().unwrap());
        let mut producer = pane.view_producer.try_recv().unwrap();
        let taken = producer.take_clearance().unwrap();
        release(pane);
        assert!(old.upgrade().is_none());
        pane.activate_display();
        assert!(pane.display_view().is_none());
        check_clearance(&mut app, pane_id, &[65]);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        taken.apply(pane_id, pane.parser.lock().grid_mut());
        assert_eq!(pane.parser.lock().grid().dirty_count(), 65);
        pane.return_producer.try_send(producer).unwrap();
        check_charge(&mut app, pane_id, None);
    }
}

/// Rebinding drops a queued slice immediately. A fresh presentation on the same live grid
/// must charge its own slice and retire only the newly presented row, not the old full mask.
#[test]
fn clearance_charge_rebind_discards_queued_work_before_a_new_receipt() {
    let (mut app, pane_id) = fixture(65);
    queue_clearance(&mut app, pane_id, AckRows::All);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let previous = pane.display_key();
    pane.detach_display();
    assert_ne!(pane.display_key().owner_epoch, previous.owner_epoch);
    assert!(!pane.publication.has_pending_clearance());
    check_charge(&mut app, pane_id, None);
    app.registry.pane_mut(pane_id).unwrap().activate_display();
    queue_clearance(&mut app, pane_id, AckRows::Rows([64].into_iter().collect()));
    check_clearance(&mut app, pane_id, &[65]);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    pane.service_local_clearance(pane_id);
    assert!(pane.parser.lock().grid().dirty_rows().eq(0..64));
    check_charge(&mut app, pane_id, Some(65));
}

/// A detached slice keeps its original height until release. A changed live grid cannot
/// accept that clearance, even when the UI has not yet observed the resize.
#[test]
fn clearance_charge_taken_before_resize_uses_the_original_length() {
    let (mut app, pane_id) = fixture(512);
    queue_clearance(&mut app, pane_id, AckRows::All);
    let pane = app.registry.pane(pane_id).unwrap();
    let mut producer = pane.view_producer.try_recv().unwrap();
    let taken = producer.take_clearance().unwrap();
    pane.parser.lock().resize(8, 4);
    check_clearance(&mut app, pane_id, &[512]);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    taken.apply(pane_id, pane.parser.lock().grid_mut());
    assert_eq!(pane.parser.lock().grid().dirty_count(), 4);
    pane.return_producer.try_send(producer).unwrap();
    check_charge(&mut app, pane_id, Some(512));
}

/// The producer takes and applies a full batch without heap storage. Warm the parser lock
/// outside the allocation scope; the worker holds it during apply but not during take.
#[test]
fn clearance_charge_worker_take_and_apply_need_no_scratch() {
    use crate::lib_tests::CountAllocations;

    let counter = CountAllocations::start();
    let control = std::hint::black_box(vec![None::<u64>; 512].into_boxed_slice());
    let peak = counter.peak_bytes();
    drop(counter);
    assert!(peak >= std::mem::size_of_val(control.as_ref()));
    drop(control);
    let (mut app, pane_id) = fixture(512);
    queue_clearance(&mut app, pane_id, AckRows::All);
    let pane = app.registry.pane(pane_id).unwrap();
    let mut producer = pane.view_producer.try_recv().unwrap();
    let counter = CountAllocations::start();
    let batch = producer.take_clearance().unwrap();
    let take_calls = counter.count();
    drop(counter);
    let mut guard = pane.parser.lock();
    let counter = CountAllocations::start();
    batch.apply(pane_id, guard.grid_mut());
    let apply_calls = counter.count();
    drop(counter);
    assert_eq!((take_calls, apply_calls), (0, 0));
    assert_eq!(guard.grid().dirty_count(), 0);
    drop(guard);
    pane.return_producer.try_send(producer).unwrap();
    check_charge(&mut app, pane_id, Some(512));
}

/// A busy parser cannot produce a partial owner sample. Retain the previous charge until
/// the parser is available, then pick up the queued slice without taking or clearing it.
#[test]
fn clearance_charge_busy_parser_defers_the_whole_sample() {
    // Bound a regression that waits on the parser held by this same thread.
    #[cfg(any(windows, unix))]
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, pane_id) = fixture(65);
    check_charge(&mut app, pane_id, None);
    let pane = app.registry.pane(pane_id).unwrap();
    let parser = Arc::clone(&pane.parser);
    let owner = pane.owner.as_ref().unwrap().id();
    let before = app.governor.snapshot(owner).unwrap();
    let guard = parser.lock();
    queue_clearance(&mut app, pane_id, AckRows::All);
    assert!(measure_pane(app.registry.pane(pane_id).unwrap()).is_none());
    app.__test_charge_pane_owners();
    let busy = app.governor.snapshot(owner).unwrap();
    assert_eq!(
        busy.owner_class_bytes[ResourceClass::GridVisible],
        before.owner_class_bytes[ResourceClass::GridVisible]
    );
    assert_eq!(
        busy.owner_class_items[ResourceClass::GridVisible],
        before.owner_class_items[ResourceClass::GridVisible]
    );
    drop(guard);
    check_clearance(&mut app, pane_id, &[65]);
    assert!(app.registry.pane(pane_id).unwrap().publication.has_pending_clearance());
}
