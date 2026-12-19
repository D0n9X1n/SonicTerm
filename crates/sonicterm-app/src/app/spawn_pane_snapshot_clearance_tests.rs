use super::*;
use crate::app::{
    frame_damage::{DamageTicket, PaneDamage, ReceiptCoverage},
    pane_publication::PublishedView,
    redraw::FrameSettlement,
    spawn_pane::spawn_pane_tests::pane_and_worker_handles,
};
use sonicterm_render_model::{AckReceipt, AckRows, GridRead};

const PANE: u64 = 11;
const INDEX: usize = 2;
type View = PublishedView<PaneView>;

// Spend the initial build and return-credit wake so only a receipt can wake this worker.
fn idle() -> (PaneState, PaneVtHandles, SnapshotWorker, Arc<View>) {
    let (mut pane, handles) = pane_and_worker_handles();
    let handles = handles.with_pane_id(PANE);
    let mut worker = SnapshotWorker::start(&pane);
    pane.activate_display();
    worker.service(&handles, || {});
    assert!(pane.adopt_display_view());
    let view = pane.display_view().unwrap().clone();
    worker.service(&handles, || panic!("credit rebuilt idle output"));
    assert!(worker.wakeups().is_empty());
    (pane, handles, worker, view)
}

fn receipt(view: &View, rows: AckRows) -> AckReceipt {
    AckReceipt::from_read(INDEX, PANE, GridRead::Frozen(&view.payload.grid), rows)
}

fn wake(worker: &mut SnapshotWorker, handles: &PaneVtHandles, flush: &OutputFlush) {
    let (_output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (_policy, policy) = crossbeam_channel::bounded(1);
    let result = worker.wait_for_input(&receiver, &policy, Duration::ZERO, handles, flush, || {
        panic!("clearance emitted a display event")
    });
    assert_eq!(result, None, "missing clearance wake");
    assert!(worker.wakeups().is_empty());
}

fn settle(
    pane: &PaneState,
    ledger: &mut PaneDamage,
    ticket: DamageTicket,
    outcome: FrameSettlement,
    drawn: AckReceipt,
) -> ReceiptCoverage {
    pane.publication.settle_damage(INDEX, PANE, ledger, ticket, outcome, drawn)
}

// Neither branch may acquire images: only the frame needs the image list and its revision.
#[test]
fn receipt_only_service_never_waits_for_images() {
    let source = include_str!("spawn_pane_snapshot.rs").replace("\r\n", "\n");
    let (_, worker) = source.split_once("fn capture_worker_view(").unwrap();
    let (worker, _) = worker.split_once("\n}\n").unwrap();
    assert!(worker.contains("WorkerView::Capture(request)"));
    assert!(!source.contains("inline_images") && !source.contains("try_snapshot"));
    assert!(worker.contains("WorkerView::Clear("));
}

// A UI receipt needs neither live resource. The idle worker must retire just the drawn row
// without PTY input, another publication, a new output generation or a second wake.
#[test]
fn presented_row_wakes_idle_worker_without_capture() {
    let (pane, handles, mut worker, view) = idle();
    let mut ledger = PaneDamage::default();
    let ticket = ledger.begin(INDEX, PANE, &view).unwrap();
    let drawn = receipt(&view, AckRows::Rows([1].into_iter().collect()));
    {
        let parser = pane.parser.lock();
        let _images = pane.inline_images.lock();
        assert_eq!(
            settle(&pane, &mut ledger, ticket, FrameSettlement::Presented, drawn),
            ReceiptCoverage::Partial
        );
        assert_eq!(parser.grid().dirty_count(), 24);
    }
    wake(&mut worker, &handles, &OutputFlush::new(PANE, &handles));
    let parser = pane.parser.lock();
    assert!(!parser.grid().is_row_dirty(1));
    assert_eq!(parser.grid().dirty_count(), 23);
    assert!(!pane.publication.has_ready());
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), &view));
    assert_eq!(handles.output_generation.load(Ordering::Acquire), view.output_generation);
    assert!(!handles.output_outstanding.load(Ordering::Acquire));
}

fn present(pane: &PaneState, ledger: &mut PaneDamage, rows: AckRows) -> ReceiptCoverage {
    let view = pane.display_view().unwrap();
    let ticket = ledger.begin(INDEX, PANE, view).unwrap();
    settle(pane, ledger, ticket, FrameSettlement::Presented, receipt(view, rows))
}

// A receipt-only wake must clear the drawn row while another thread still holds the images.
// The holder times out to unblock a regression, but only an explicit release counts as success.
#[test]
fn receipt_only_wake_clears_the_drawn_row_while_images_are_locked() {
    const WAIT: Duration = Duration::from_secs(10);
    let (pane, handles, mut worker, _) = idle();
    let flush = OutputFlush::new(PANE, &handles);
    let images = Arc::clone(&handles.inline_images);
    let (acquired, ready) = crossbeam_channel::bounded(1);
    let (release, resume) = crossbeam_channel::bounded(1);
    std::thread::scope(|scope| {
        let holder = scope.spawn(move || {
            let guard = images.lock();
            acquired.try_send(()).unwrap();
            let released = resume.recv_timeout(WAIT);
            drop(guard);
            released
        });
        ready.recv_timeout(WAIT).unwrap();
        let drawn = AckRows::Rows([1].into_iter().collect());
        assert_eq!(present(&pane, &mut PaneDamage::default(), drawn), ReceiptCoverage::Partial);
        assert!(pane.parser.lock().grid().is_row_dirty(1));
        wake(&mut worker, &handles, &flush);
        assert!(!pane.parser.lock().grid().is_row_dirty(1));
        let sent = release.try_send(());
        assert_eq!(holder.join().unwrap(), Ok(()), "image holder timed out before release");
        sent.unwrap();
    });
}

// A full ready slot cannot defer clearance. The older commit can retire its unchanged rows,
// but not the write in the waiting replacement or that replacement's output generation.
#[test]
fn full_ready_slot_keeps_newer_dirt_and_its_publication() {
    let (mut pane, handles, mut worker, view) = idle();
    pane.parser.lock().grid_mut().row_mut(2)[0].ch = 'x';
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    worker.service(&handles, || {});
    assert!(pane.publication.has_ready());
    assert_eq!(
        present(&pane, &mut PaneDamage::default(), AckRows::All),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    wake(&mut worker, &handles, &OutputFlush::new(PANE, &handles));
    assert_eq!(pane.parser.lock().grid().dirty_rows().collect::<Vec<_>>(), [2]);
    assert!(pane.adopt_display_view());
    let next = pane.display_view().unwrap();
    assert_eq!(next.serial, view.serial + 1);
    assert_eq!(next.output_generation, view.output_generation + 1);
}

// The UI can take a waiting replacement between receipts. Both masks must share one wake
// without extending the earlier row's ceiling to the later publication's generation.
#[test]
fn one_wake_preserves_distinct_ceilings_across_commits() {
    let (mut pane, handles, mut worker, _) = idle();
    let mut ledger = PaneDamage::default();
    for row in [0, 1] {
        pane.parser.lock().grid_mut().row_mut(row)[0].ch = 'x';
    }
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    worker.service(&handles, || {});
    for rows in [[0, 3], [1, 2]] {
        if rows[0] == 1 {
            assert!(pane.adopt_display_view());
        }
        assert_eq!(
            present(&pane, &mut ledger, AckRows::Rows(rows.into_iter().collect())),
            ReceiptCoverage::Partial
        );
        assert_eq!(worker.wakeups().len(), 1);
    }
    wake(&mut worker, &handles, &OutputFlush::new(PANE, &handles));
    let parser = pane.parser.lock();
    let clean = (0..24).filter(|&row| !parser.grid().is_row_dirty(row)).collect::<Vec<_>>();
    assert_eq!(clean, [1, 2, 3]);
}

// Malformed receipts, nonpresentations, superseded attempts and empty masks cannot rearm an
// idle worker. A later valid attempt must still be able to spend its own receipt.
#[test]
fn only_a_current_presented_attempt_with_drawn_rows_signals() {
    let (pane, handles, mut worker, view) = idle();
    let mut ledger = PaneDamage::default();
    let valid = receipt(&view, AckRows::All);
    for (outcome, drawn) in [
        (FrameSettlement::Cached, valid.clone()),
        (FrameSettlement::Failed, valid.clone()),
        (FrameSettlement::Presented, AckReceipt { index: INDEX + 1, ..valid.clone() }),
        (FrameSettlement::Presented, AckReceipt { pane_id: PANE + 1, ..valid.clone() }),
    ] {
        let ticket = ledger.begin(INDEX, PANE, &view).unwrap();
        assert_eq!(settle(&pane, &mut ledger, ticket, outcome, drawn), ReceiptCoverage::Rejected);
    }
    let stale = ledger.begin(INDEX, PANE, &view).unwrap();
    assert_eq!(
        present(&pane, &mut ledger, AckRows::Rows(Default::default())),
        ReceiptCoverage::Partial
    );
    assert_eq!(
        settle(&pane, &mut ledger, stale, FrameSettlement::Presented, valid),
        ReceiptCoverage::Rejected
    );
    assert!(worker.wakeups().is_empty());
    assert_eq!(pane.parser.lock().grid().dirty_count(), 24);
    assert_eq!(
        present(&pane, &mut ledger, AckRows::All),
        ReceiptCoverage::Complete { output_generation: 0 }
    );
    wake(&mut worker, &handles, &OutputFlush::new(PANE, &handles));
    assert_eq!(pane.parser.lock().grid().dirty_count(), 0);
}

// A misrouted ledger can agree with its own receipt but not the pane's validated layout
// entry. Reject it before merging or it could displace an already queued, valid ceiling.
#[test]
fn wrong_layout_binding_cannot_displace_a_valid_receipt() {
    let (pane, handles, mut worker, view) = idle();
    let rows = AckRows::Rows([3].into_iter().collect());
    assert_eq!(present(&pane, &mut PaneDamage::default(), rows), ReceiptCoverage::Partial);
    for (index, pane_id) in [(INDEX, PANE + 1), (INDEX + 1, PANE)] {
        let mut other = PaneDamage::default();
        let ticket = other.begin(index, pane_id, &view).unwrap();
        let drawn = AckReceipt { index, pane_id, ..receipt(&view, AckRows::All) };
        assert_eq!(
            settle(&pane, &mut other, ticket, FrameSettlement::Presented, drawn),
            ReceiptCoverage::Rejected
        );
    }
    wake(&mut worker, &handles, &OutputFlush::new(PANE, &handles));
    let parser = pane.parser.lock();
    assert_eq!(parser.grid().dirty_count(), 23);
    assert!(!parser.grid().is_row_dirty(3));
}

// Staging keeps the old projection borrowable. Even restoring its numeric key cannot make
// the old commitment or a ceiling already queued for it current again.
#[test]
fn demand_aba_revokes_pending_and_late_receipts() {
    for hide in [false, true] {
        let (mut pane, handles, mut worker, view) = idle();
        let mut ledger = PaneDamage::default();
        assert_eq!(
            present(&pane, &mut ledger, AckRows::All),
            ReceiptCoverage::Complete { output_generation: 0 }
        );
        let ticket = ledger.begin(INDEX, PANE, &view).unwrap();
        if hide {
            pane.hide_display();
            pane.activate_display();
        } else {
            pane.request_view(crate::app::pane_publication::ViewKey {
                style_epoch: 8,
                ..view.key()
            });
            pane.request_view(view.key());
            assert!(Arc::ptr_eq(&view, pane.display_view().unwrap()));
            assert_eq!(
                settle(
                    &pane,
                    &mut ledger,
                    ticket,
                    FrameSettlement::Presented,
                    receipt(&view, AckRows::All)
                ),
                ReceiptCoverage::Rejected
            );
        }
        worker.service(&handles, || {});
        assert_eq!(pane.parser.lock().grid().dirty_count(), 24);
        assert!(pane.adopt_display_view());
        assert_eq!(pane.display_view().unwrap().key(), view.key());
        // Identical stamps do not certify presentation for the new demand.
        let next = ledger.begin(INDEX, PANE, pane.display_view().unwrap()).unwrap();
        assert_eq!(next.damage.iter().count(), 24);
        assert_eq!(
            present(&pane, &mut ledger, AckRows::Rows([2].into_iter().collect())),
            ReceiptCoverage::Partial
        );
        wake(&mut worker, &handles, &OutputFlush::new(PANE, &handles));
        assert_eq!(pane.parser.lock().grid().dirty_count(), 23);
        assert!(!pane.parser.lock().grid().is_row_dirty(2));
    }
}

// The live parser and the worker's binding, not coordinates offered by a receipt, decide
// whether a queued full mask may clear. An unrelated worker must not consume future work.
#[test]
fn worker_rechecks_binding_grid_screen_size_and_owner() {
    for change in ["pane", "grid", "screen", "size", "owner"] {
        let (mut pane, handles, mut worker, _) = idle();
        let mut ledger = PaneDamage::default();
        assert_eq!(
            present(&pane, &mut ledger, AckRows::All),
            ReceiptCoverage::Complete { output_generation: 0 }
        );
        assert_eq!(worker.wakeups().len(), 1);
        let mut bound = handles.clone();
        match change {
            "pane" => bound = bound.with_pane_id(PANE + 1),
            "grid" => *pane.parser.lock().grid_mut() = sonicterm_grid::grid::Grid::new(80, 24),
            "screen" => {
                let mut parser = pane.parser.lock();
                parser.grid_mut().enter_alt_screen();
                parser.grid_mut().leave_alt_screen();
            }
            "size" => {
                let mut parser = pane.parser.lock();
                parser.resize(81, 24);
                parser.resize(80, 24);
            }
            "owner" => pane.detach_display(),
            _ => unreachable!(),
        }
        wake(&mut worker, &bound, &OutputFlush::new(PANE, &bound));
        worker.service(&handles, || panic!("duplicate publication"));
        assert_eq!(pane.parser.lock().grid().dirty_count(), 24, "{change}");
    }
}

// A display wake cannot expose an open synchronized batch. Its flush must still service the
// receipt by the deadline, retaining the new write on row zero.
#[test]
fn clearance_wake_does_not_release_a_synchronized_prefix() {
    use super::super::spawn_pane_tests::{published_deadline, test_base, worker_step};
    let (pane, handles, mut worker, _) = idle();
    let mut flush = OutputFlush::new(PANE, &handles);
    let mut sends = Vec::new();
    worker_step(&handles, &mut flush, b"\x1b[?2026hA", test_base(), &mut sends);
    let deadline = published_deadline(&handles);
    assert_eq!(
        present(&pane, &mut PaneDamage::default(), AckRows::All),
        ReceiptCoverage::Complete { output_generation: 0 }
    );
    wake(&mut worker, &handles, &flush);
    flush.on_quiet(&handles, deadline - Duration::from_nanos(1), || panic!("early flush"));
    assert!(sends.is_empty());
    assert!(!pane.publication.has_ready());
    flush.on_quiet(&handles, deadline, || worker.flush(&handles, || sends.push(1)));
    assert_eq!(sends, [1]);
    assert!(pane.publication.has_ready());
    assert_eq!(pane.parser.lock().grid().dirty_rows().collect::<Vec<_>>(), [0]);
}

// Handback does not give the UI permission to clear a live receipt. A later live service
// can still consume the batch even if local publication already sampled the coalesced wake.
#[test]
fn local_service_leaves_pending_clearance_for_live_custody() {
    let (mut pane, handles, worker, _) = idle();
    assert_eq!(
        present(&pane, &mut PaneDamage::default(), AckRows::All),
        ReceiptCoverage::Complete { output_generation: 0 }
    );
    worker.finish();
    assert!(!pane.service_local_view());
    assert_eq!(pane.parser.lock().grid().dirty_count(), 24);
    let mut resumed = SnapshotWorker::start(&pane);
    resumed.service(&handles, || panic!("handback repeated the commit"));
    assert_eq!(pane.parser.lock().grid().dirty_count(), 0);
}
