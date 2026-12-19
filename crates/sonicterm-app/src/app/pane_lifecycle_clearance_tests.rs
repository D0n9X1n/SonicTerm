//! Local row retirement runs on a posted event, never in the present callback.

use super::*;
use crate::app::{
    frame_damage::{PaneDamage, ReceiptCoverage},
    redraw::FrameSettlement,
    App, Config, Keymap, Theme,
};
use sonicterm_render_model::{AckReceipt, AckRows, GridRead};

fn fixture() -> (App, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("local");
    (app, pane_id)
}

fn present(
    pane: &PaneState,
    pane_id: u64,
    rows: &[usize],
    outcome: FrameSettlement,
) -> ReceiptCoverage {
    let view = pane.display_view().unwrap();
    let mut ledger = PaneDamage::default();
    let ticket = ledger.begin(0, pane_id, view).unwrap();
    let receipt = AckReceipt::from_read(
        0,
        pane_id,
        GridRead::Frozen(&view.payload.grid),
        AckRows::Rows(rows.iter().copied().collect()),
    );
    pane.publication.settle_damage(0, pane_id, &mut ledger, ticket, outcome, receipt)
}

fn schedule(pane: &PaneState) -> Option<u64> {
    let mut queued = None;
    pane.schedule_local_clearance(|ticket| {
        assert!(queued.replace(ticket).is_none());
        true
    });
    queued
}

// No positive coverage, no local work. A refused post returns its ticket, and later
// distinct receipts share one service turn. Row zero changes after its receipt.
#[test]
fn local_receipt_schedule_coalesces_only_positive_coverage_and_preserves_new_dirt() {
    let (mut app, pane_id) = fixture();
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!(present(pane, pane_id, &[1], FrameSettlement::Cached), ReceiptCoverage::Rejected);
    assert!(schedule(pane).is_none());
    assert_eq!(present(pane, pane_id, &[], FrameSettlement::Presented), ReceiptCoverage::Partial);
    assert!(schedule(pane).is_none());
    assert_eq!(
        present(pane, pane_id, &[0, 1], FrameSettlement::Presented),
        ReceiptCoverage::Partial
    );
    let mut refused = None;
    pane.schedule_local_clearance(|ticket| {
        refused = Some(ticket);
        false
    });
    let queued = schedule(pane).unwrap();
    assert_ne!(refused.unwrap(), queued);
    assert_eq!(present(pane, pane_id, &[2], FrameSettlement::Presented), ReceiptCoverage::Partial);
    assert!(schedule(pane).is_none());
    let parser = Arc::clone(&pane.parser);
    parser.lock().advance(b"X");
    app.handle_local_view_released(pane_id, queued);
    let guard = parser.lock();
    assert!(guard.grid().is_row_dirty(0));
    assert!(!guard.grid().is_row_dirty(1));
    assert!(!guard.grid().is_row_dirty(2));
    assert!(guard.grid().is_row_dirty(3));
    assert!(schedule(app.registry.pane(pane_id).unwrap()).is_none());
}

// Capturing a newer generation at the same demand can cancel its own reader retry, not
// the queued retirement of another unchanged row from the prior presentation.
#[test]
fn local_receipt_survives_intervening_capture() {
    let (mut app, pane_id) = fixture();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    assert_eq!(present(pane, pane_id, &[1], FrameSettlement::Presented), ReceiptCoverage::Partial);
    let queued = schedule(pane).unwrap();
    pane.parser.lock().advance(b"X");
    crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.adopt_display_view());
    assert!(pane.parser.lock().grid().is_row_dirty(1));
    app.handle_local_view_released(pane_id, queued);
    assert!(!app.registry.pane(pane_id).unwrap().parser.lock().grid().is_row_dirty(1));
}

// The slot is exclusive: a live worker takes the receipt even if an earlier UI event
// arrives after custody transfer. Its pending work must survive until handback.
#[test]
fn local_receipt_never_spends_worker_custody() {
    let (mut app, pane_id) = fixture();
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!(present(pane, pane_id, &[1], FrameSettlement::Presented), ReceiptCoverage::Partial);
    let queued = schedule(pane).unwrap();
    let producer = pane.view_producer.try_recv().unwrap();
    app.handle_local_view_released(pane_id, queued);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(pane.parser.lock().grid().is_row_dirty(1));
    assert!(schedule(pane).is_none());
    pane.change_signal.reader_released(|_| panic!("worker-owned retry"));
    pane.return_producer.try_send(producer).unwrap();
    let next = schedule(pane).unwrap();
    app.handle_local_view_released(pane_id, next);
    assert!(!app.registry.pane(pane_id).unwrap().parser.lock().grid().is_row_dirty(1));
}

// A queued notice carries no row authority across a hide/show or numeric id reuse.
#[test]
fn local_receipt_cannot_clear_a_reopened_or_replaced_pane() {
    for replace in [false, true] {
        let (mut app, pane_id) = fixture();
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let previous = pane.display_key();
        assert_eq!(
            present(pane, pane_id, &[1], FrameSettlement::Presented),
            ReceiptCoverage::Partial
        );
        let queued = schedule(pane).unwrap();
        if replace {
            let replacement = PaneState::new_with_media_pool(
                Arc::new(crate::app::Mutex::new(crate::app::Parser::new(crate::app::Grid::new(
                    80, 24,
                )))),
                None,
                &app.inline_media_pool,
            );
            let owner = app.registry.window_of_pane(pane_id).unwrap();
            let mut retired = app
                .registry
                .windows
                .get_mut(&owner)
                .unwrap()
                .panes
                .insert_for_test(pane_id, replacement)
                .unwrap();
            retired.retire_display();
            assert!(!retired.change_signal.take_local_view_wake(queued));
        } else {
            pane.hide_display();
        }
        let pane = app.registry.pane_mut(pane_id).unwrap();
        pane.activate_display();
        assert_eq!(pane.display_key() == previous, !replace);
        // The fresh receipt is pending but not armed. A stale ticket cannot service it.
        assert_eq!(
            present(pane, pane_id, &[2], FrameSettlement::Presented),
            ReceiptCoverage::Partial
        );
        app.handle_local_view_released(pane_id, queued);
        let pane = app.registry.pane(pane_id).unwrap();
        assert!(pane.parser.lock().grid().is_row_dirty(1));
        assert!(pane.parser.lock().grid().is_row_dirty(2));
        let fresh = schedule(pane).unwrap();
        app.handle_local_view_released(pane_id, fresh);
        assert!(!app.registry.pane(pane_id).unwrap().parser.lock().grid().is_row_dirty(2));
    }
}

// With no queued ticket to suppress the next post, the signal itself must disarm on hide
// or retirement. Neither path may depend on the transport closing the signal later.
#[test]
fn local_receipt_unposted_retry_dies_with_its_display_binding() {
    for retire in [false, true] {
        let (mut app, pane_id) = fixture();
        let pane = app.registry.pane_mut(pane_id).unwrap();
        pane.change_signal.arm_local_clearance();
        if retire {
            pane.close_view();
        } else {
            pane.deactivate_view();
        }
        pane.change_signal.reader_released(|_| panic!("stale local arm: retire={retire}"));
    }
}

// A direct App has no proxy. Returning its exact unsent ticket must neither consume
// the receipt nor cancel a newer reader's post.
#[test]
fn native_clearance_failed_post_preserves_pending_rows_and_newer_credit() {
    let (mut app, pane_id) = fixture();
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!(present(pane, pane_id, &[1], FrameSettlement::Presented), ReceiptCoverage::Partial);
    let first = schedule(pane).unwrap();
    app.post_local_clearances(smallvec::smallvec![(pane_id, first)]);
    assert!(pane.publication.has_pending_clearance());
    let next = schedule(pane).unwrap();
    assert_ne!(first, next);
    app.post_local_clearances(smallvec::smallvec![(pane_id, first)]);
    assert!(schedule(pane).is_none());
    assert!(pane.parser.lock().grid().is_row_dirty(1));
    app.handle_local_view_released(pane_id, next);
    assert!(!app.registry.pane(pane_id).unwrap().parser.lock().grid().is_row_dirty(1));
}
