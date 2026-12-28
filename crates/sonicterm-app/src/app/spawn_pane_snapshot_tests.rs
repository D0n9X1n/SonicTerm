use super::*;
use crate::app::pane_publication::ViewKey;
use crate::app::spawn_pane::spawn_pane_tests::pane_and_worker_handles;
use sonicterm_mcp_server::test_support::SignalProbe;
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::Selection;

// Exercise the private worker path with the window fixture's own pane and counter handles.
// Joining after notification separates completed producer work from the UI's first take.
impl PaneState {
    pub(in crate::app) fn service_overlay_on_worker(&self, pane_id: u64) {
        let handles = PaneVtHandles::from_pane_state(self).with_pane_id(pane_id);
        let mut worker = SnapshotWorker::start(self);
        std::thread::spawn(move || {
            let mut notifications = 0;
            worker.service(&handles, || notifications += 1);
            assert_eq!(notifications, 1);
            worker.service(&handles, || panic!("duplicate publication before take"));
            worker.finish();
        })
        .join()
        .unwrap();
        assert!(self.publication.has_ready());
    }
}

fn key(pane: &PaneState) -> ViewKey {
    ViewKey { layout_epoch: 1, style_epoch: 1, ..pane.display_key() }
}

fn search_field(pane: &PaneState, query: &str) -> SearchState {
    let mut search = SearchState::new();
    search.bind_pane(7);
    search.set_query(query, pane.parser.lock().grid());
    search
}

/// Only an edit replaces demand. A ready view and a build in progress must both lose to a newer query.
#[test]
fn overlay_query_supersedes_ready_and_building_at_one_generation() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    let mut search = search_field(&pane, "one");
    pane.request_overlay_view(requested, 7, Some(&mut search), 0, None, None);
    worker.service(&handles, || {});
    assert!(pane.publication.has_ready());
    search.set_cursor(0);
    pane.request_overlay_view(requested, 7, Some(&mut search), 0, None, None);
    assert!(worker.wakeups().is_empty());
    assert!(pane.publication.has_ready());
    search.set_query("two", pane.parser.lock().grid());
    pane.request_overlay_view(requested, 7, Some(&mut search), 0, None, None);
    assert!(!pane.publication.has_ready());
    assert!(pane.take_ready_view(requested).is_none());
    worker.producer.service_viewport(
        0,
        |request| {
            // Supersede a complete capture, not an empty receipt-only operation.
            let obsolete = capture_worker_view(&handles, WorkerView::Capture(request)).unwrap();
            search.set_query("three", pane.parser.lock().grid());
            pane.request_overlay_view(requested, 7, Some(&mut search), 0, None, None);
            Some(obsolete)
        },
        || panic!("superseded overlay notified"),
    );
    assert!(!pane.publication.has_ready());
    worker.service(&handles, || {});
    let current = pane.take_ready_view(requested).unwrap();
    assert_eq!(current.output_generation, 0);
    assert!(current.payload.overlay.is_some());
    search.set_query("four", pane.parser.lock().grid());
    pane.request_overlay_view(requested, 7, Some(&mut search), 0, None, None);
    assert!(pane.committed_view(requested).is_none());
}

/// The same parser guard freezes the rows and scans all history. Only the current commit may update the field.
#[test]
fn overlay_publication_tracks_output_and_preserves_navigation_and_one_shot_work() {
    use crate::app::pane_overlay::OverlayTarget;
    use crate::app::spawn_pane::spawn_pane_tests::counting_worker_handles;
    use crate::app::status_line::SelStatus;
    let (mut pane, handles) = counting_worker_handles(&Arc::default());
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    let mut field = search_field(&pane, "hit");
    let builds = field.work().matcher_builds;
    pane.request_overlay_view(requested, 7, Some(&mut field), 0, None, None);
    process_pane_vt_batch_and_publish(
        &handles,
        b"hit\r\n".repeat(32),
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    worker.service(&handles, || {
        assert!(pane.parser.try_lock().is_some());
        assert!(pane.inline_images.try_lock().is_some());
    });
    let ready = pane.take_ready_view(requested).unwrap();
    assert_eq!(ready.payload.grid.view_top_abs(), 9);
    assert!(ready.payload.grid.row_at_abs(0).is_none());
    let apply = |pane: &PaneState,
                 view: &Arc<crate::app::pane_publication::PublishedView<PaneView>>,
                 field: &mut SearchState| {
        pane.apply_view_overlay(
            view.key(),
            view,
            OverlayTarget {
                pane_id: 7,
                search: Some(field),
                selection_epoch: 0,
                selection: &mut None,
                copy_range: None,
                anchor: &mut (0, 0),
                status: &mut SelStatus::default(),
            },
        )
    };
    let work = apply(&pane, &ready, &mut field).unwrap().unwrap();
    assert_eq!(work.search.as_ref().unwrap().refreshes, 1);
    assert_eq!(work.cells_read, None);
    assert_eq!(field.matches.len(), 32);
    assert_eq!(field.current_match().unwrap().row, 9);
    assert_eq!(field.work().matcher_builds, builds);
    field.next();
    field.select_all();
    assert!(apply(&pane, &ready, &mut field).unwrap().is_none());
    assert_eq!(field.current_match().unwrap().row, 10);
    assert_eq!(field.selected_text(), Some("hit"));
    pane.request_view(ViewKey { style_epoch: 2, ..requested });
    worker.service(&handles, || {});
    let moved = pane.take_ready_view(ViewKey { style_epoch: 2, ..requested }).unwrap();
    assert!(Arc::ptr_eq(
        ready.payload.overlay.as_ref().unwrap(),
        moved.payload.overlay.as_ref().unwrap()
    ));
    assert!(apply(&pane, &ready, &mut field).is_err());
    assert!(apply(&pane, &moved, &mut field).unwrap().is_none());
    pane.detach_display();
    assert!(apply(&pane, &moved, &mut field).is_err());
    assert!(pane.committed_view(moved.key()).is_none());
}

/// A tab's existing field follows focus without retyping. A held view of the former pane cannot rebind it.
#[test]
fn overlay_same_tab_focus_switch_binds_before_capture_and_rejects_old_pane() {
    use crate::app::pane_overlay::OverlayTarget;
    use crate::app::status_line::SelStatus;
    let (mut first, first_handles) = pane_and_worker_handles();
    let (mut next, next_handles) = pane_and_worker_handles();
    for (handles, bytes) in [(&first_handles, &b"---hit hit"[..]), (&next_handles, &b"hit"[..])] {
        process_pane_vt_batch_and_publish(
            handles,
            bytes,
            None,
            &mut None,
            &mut SyncLatch::default(),
            None,
            |_| {},
        );
    }
    let mut field = search_field(&first, "hit");
    let epoch = field.query_epoch();
    let mut first_worker = SnapshotWorker::start(&first);
    let mut next_worker = SnapshotWorker::start(&next);
    first.request_overlay_view(key(&first), 7, Some(&mut field), 0, None, None);
    first_worker.service(&first_handles, || {});
    let old = first.take_ready_view(key(&first)).unwrap();
    next.request_overlay_view(key(&next), 8, Some(&mut field), 0, None, None);
    next_worker.service(&next_handles, || {});
    let new = next.take_ready_view(key(&next)).unwrap();
    let mut status = SelStatus::default();
    let mut anchor = (0, 0);
    let mut selection = None;
    let mut apply = |pane: &PaneState,
                     view: &Arc<crate::app::pane_publication::PublishedView<PaneView>>,
                     pane_id| {
        pane.apply_view_overlay(
            key(pane),
            view,
            OverlayTarget {
                pane_id,
                search: Some(&mut field),
                selection_epoch: 0,
                selection: &mut selection,
                copy_range: None,
                anchor: &mut anchor,
                status: &mut status,
            },
        )
    };
    assert!(apply(&first, &old, 8).is_err());
    assert!(apply(&next, &new, 8).is_ok());
    assert!(apply(&first, &old, 7).is_err());
    assert_eq!(field.query_epoch(), epoch);
    assert_eq!(field.current_match().unwrap().col_start, 0);
    assert_eq!(field.matches.len(), 1);
    assert_eq!(field.work().matcher_builds, 1);
}

/// A changed range revokes the prior credit. Local custody uses the same preparation path after handoff.
#[test]
fn overlay_selection_demand_survives_handoff_and_rejects_stale_epochs() {
    use crate::app::pane_overlay::OverlayTarget;
    use crate::app::spawn_pane::spawn_pane_tests::counting_worker_handles;
    use crate::app::status_line::SelStatus;
    let (mut pane, handles) = counting_worker_handles(&Arc::default());
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    process_pane_vt_batch_and_publish(
        &handles,
        b"text",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    let range = Some(((0, 0), (3, 0)));
    pane.request_overlay_view(requested, 7, None, 1, None, range);
    worker.service(&handles, || {});
    pane.request_overlay_view(requested, 7, None, 2, None, range);
    assert!(pane.take_ready_view(requested).is_none());
    worker.finish();
    assert!(pane.service_local_view());
    let ready = pane.take_ready_view(requested).unwrap();
    let mut status = SelStatus::default();
    let mut apply = |epoch| {
        pane.apply_view_overlay(
            requested,
            &ready,
            OverlayTarget {
                pane_id: 7,
                search: None,
                selection_epoch: epoch,
                selection: &mut None,
                copy_range: range,
                anchor: &mut (0, 0),
                status: &mut status,
            },
        )
    };
    assert!(apply(1).is_err());
    assert_eq!(apply(2).unwrap().unwrap().cells_read, Some(4));
    assert!(apply(2).unwrap().is_none());
    assert_eq!(status.counted_extent().unwrap().chars, 4);
    pane.request_overlay_view(requested, 7, None, 3, None, None);
    assert!(pane.service_local_view());
    assert!(pane.take_ready_view(requested).unwrap().payload.overlay.is_none());
}

/// One history row is retained; the next newline evicts row zero and rebases row one.
fn combined_overlay(
    pane: &mut PaneState,
    handles: &PaneVtHandles,
    row: u64,
) -> (SearchState, Selection) {
    pane.parser.lock().grid_mut().set_scrollback_limit(1);
    process_pane_vt_batch_and_publish(
        handles,
        b"abc\r\n".repeat(24),
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    let mut search = search_field(pane, "hit");
    let selected = {
        let parser = pane.parser.lock();
        let grid = parser.grid();
        assert_eq!(grid.scrollback_len(), 1);
        let mut selected = Selection::new(row, 0).with_content_state(
            7,
            grid.content_seq(),
            false,
            grid.scrollback_evicted(),
        );
        selected.extend(row, 2);
        selected.with_content_fingerprint(grid)
    };
    pane.request_overlay_view(key(pane), 7, Some(&mut search), 1, Some(selected), None);
    process_pane_vt_batch_and_publish(
        handles,
        b"\r\n",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    (search, selected)
}

/// Applying the eviction once cannot strand search on replay or on subsequent output at the same edit epoch.
#[test]
fn combined_overlay_clear_replays_and_accepts_later_hits() {
    use crate::app::{pane_overlay::OverlayTarget, status_line::SelStatus};
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let (mut search, selected) = combined_overlay(&mut pane, &handles, 0);
    let mut selection = Some(selected);
    let requested = key(&pane);
    let apply = |pane: &PaneState, search: &mut SearchState, selection: &mut Option<Selection>| {
        pane.apply_view_overlay(
            requested,
            pane.committed_view(requested).unwrap(),
            OverlayTarget {
                pane_id: 7,
                search: Some(search),
                selection_epoch: 1,
                selection,
                copy_range: None,
                anchor: &mut (0, 0),
                status: &mut SelStatus::default(),
            },
        )
    };
    worker.service(&handles, || {});
    pane.take_ready_view(requested).unwrap();
    // A user clear that was never applied by this demand is not an eviction projection.
    assert!(apply(&pane, &mut search, &mut None).is_err());
    assert!(apply(&pane, &mut search, &mut selection).is_ok());
    assert!(selection.is_none());
    assert!(apply(&pane, &mut search, &mut selection).unwrap().is_none());
    assert!(apply(&pane, &mut search, &mut Some(selected)).is_err());
    process_pane_vt_batch_and_publish(
        &handles,
        b"hit",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    worker.service(&handles, || {});
    pane.take_ready_view(requested).unwrap();
    assert!(apply(&pane, &mut search, &mut selection).is_ok());
    assert!(selection.is_none());
    assert_eq!(search.matches.len(), 1);
    assert_eq!(search.last_revision, pane.parser.lock().grid().revision());
}

/// Navigation can see an accepted range while newer work occupies the ready slot. Only a new edit revokes it.
#[test]
fn combined_overlay_navigation_preserves_rebased_and_cleared_credit() {
    use crate::app::{pane_overlay::OverlayTarget, status_line::SelStatus};
    for row in [1, 0] {
        let (mut pane, handles) = pane_and_worker_handles();
        let mut worker = SnapshotWorker::start(&pane);
        let (mut search, selected) = combined_overlay(&mut pane, &handles, row);
        let mut selection = Some(selected);
        let requested = key(&pane);
        worker.service(&handles, || {});
        let first = pane.take_ready_view(requested).unwrap();
        pane.apply_view_overlay(
            requested,
            &first,
            OverlayTarget {
                pane_id: 7,
                search: Some(&mut search),
                selection_epoch: 1,
                selection: &mut selection,
                copy_range: None,
                anchor: &mut (row, 0),
                status: &mut SelStatus::default(),
            },
        )
        .unwrap();
        assert_eq!(selection.map(|range| range.start.0), (row == 1).then_some(0));
        // The next eviction may already have cleared the worker's range, but not the UI's.
        process_pane_vt_batch_and_publish(
            &handles,
            b"hit\r\n",
            None,
            &mut None,
            &mut SyncLatch::default(),
            None,
            |_| {},
        );
        worker.service(&handles, || {});
        assert!(pane.publication.has_ready());
        search.select_all();
        pane.request_overlay_view(requested, 7, Some(&mut search), 1, selection, None);
        assert!(pane.publication.has_ready(), "lost ready credit for row {row}");
        assert!(Arc::ptr_eq(&first, pane.committed_view(requested).unwrap()));
        assert!(worker.wakeups().is_empty());
        let second = pane.take_ready_view(requested).unwrap();
        assert_eq!(second.serial, first.serial + 1);
        pane.request_overlay_view(requested, 7, Some(&mut search), 2, None, None);
        assert!(pane.committed_view(requested).is_none());
        worker.service(&handles, || {});
        assert!(pane.take_ready_view(requested).is_some());
    }
}

/// A delayed viewport request from a former owner must not evict either replacement of the new owner.
#[test]
fn combined_overlay_stale_viewport_request_cannot_revoke_new_owner_credit() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let old = key(&pane);
    pane.detach_display();
    let current = key(&pane);
    let mut search = search_field(&pane, "hit");
    pane.request_overlay_view(current, 7, Some(&mut search), 1, None, None);
    worker.service(&handles, || {});
    let committed = pane.take_ready_view(current).unwrap();
    process_pane_vt_batch_and_publish(
        &handles,
        b"hit",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    worker.service(&handles, || {});
    pane.request_view(old);
    assert!(pane.publication.has_ready());
    assert!(Arc::ptr_eq(&committed, pane.committed_view(current).unwrap()));
    assert_eq!(pane.take_ready_view(current).unwrap().serial, committed.serial + 1);
}

/// Deactivation drops both the producer's scan and the edit seed without waiting for another PTY byte or wake.
#[test]
fn overlay_deactivation_releases_publication_while_producer_is_idle() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    let mut field = search_field(&pane, "hit");
    pane.request_overlay_view(requested, 7, Some(&mut field), 0, None, None);
    worker.service(&handles, || {});
    let ready = pane.take_ready_view(requested).unwrap();
    let witness = Arc::downgrade(ready.payload.overlay.as_ref().unwrap());
    drop(ready);
    pane.deactivate_view();
    assert!(witness.upgrade().is_none());
    pane.request_view(requested);
    worker.service(&handles, || {});
    assert!(pane.take_ready_view(requested).unwrap().payload.overlay.is_none());
}

// With both channels ready, select may choose either first. Exactly two receives must
// account for both inputs. A wake during a pending batch must not publish a prefix.
#[test]
fn simultaneous_bytes_and_view_demand_preserve_both_inputs() {
    for pending in [false, true] {
        let (mut pane, handles) = pane_and_worker_handles();
        let mut worker = SnapshotWorker::start(&pane);
        let requested = key(&pane);
        let (output, receiver) = crossbeam_channel::bounded(1);
        let (_policy, changes) = crossbeam_channel::bounded(1);
        let mut flush = OutputFlush::new(1, &handles);
        let now = Instant::now();
        if pending {
            super::super::spawn_pane_tests::worker_step(
                &handles,
                &mut flush,
                b"a",
                now,
                &mut Vec::new(),
            );
        }
        pane.request_view(requested);
        output.try_send(b'b').unwrap();
        let mut received = Vec::new();
        let mut notices = 0;
        for _ in 0..2 {
            if let Some(result) =
                worker.wait_for_input(&receiver, &changes, Duration::ZERO, &handles, &flush, || {
                    notices += 1
                })
            {
                received.push(result.unwrap());
            }
        }
        assert_eq!(received, b"b");
        assert!(worker.wakeups().is_empty());
        assert_eq!(notices, usize::from(!pending));
        assert_eq!(pane.publication.has_ready(), !pending);
        if !pending {
            assert_eq!(pane.take_ready_view(requested).unwrap().output_generation, 0);
        }
        super::super::spawn_pane_tests::worker_step(
            &handles,
            &mut flush,
            &received,
            now,
            &mut Vec::new(),
        );
        flush.on_quiet(&handles, now, || worker.flush(&handles, || notices += 1));
        let latest = pane.take_ready_view(requested).unwrap();
        assert_eq!(latest.output_generation, 1 + u64::from(pending));
        assert_eq!(latest.payload.grid.row_at_abs(0).unwrap()[usize::from(pending)].ch, 'b');
        assert_eq!(notices, 1 + usize::from(!pending));
    }
}

// Drive the real age threshold with a virtual clock. A new sub-threshold tail has
// only the quiet deadline to deliver it, even after the previous credit returned.
#[test]
fn age_flush_and_quiet_timeout_publish_one_view_each() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    pane.request_view(requested);
    let mut flush = OutputFlush::new(1, &handles);
    let start = Instant::now();
    let due = start + crate::app::PTY_REDRAW_MAX_LATENCY;
    let mut notices = 0;
    for (byte, at) in [(b'a', start), (b'b', start), (b'c', due), (b'd', due)] {
        flush.receive(1, at);
        process_pane_vt_batch_and_publish(
            &handles,
            [byte],
            None,
            &mut None,
            &mut flush.sync_latch,
            None,
            |_| {},
        );
        flush.after_batch(&handles, at, || worker.flush(&handles, || notices += 1));
        if byte == b'c' {
            let burst = pane.take_ready_view(requested).unwrap();
            assert_eq!(burst.output_generation, 3);
            assert_eq!(burst.payload.grid.cursor().col, 3);
        } else {
            assert!(!pane.publication.has_ready());
        }
    }
    assert_eq!(notices, 1);
    let (_output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (_policy, changes) = crossbeam_channel::bounded(1);
    // Exercise the actual idle select deadline: the debug spacing probe measures wall time
    // between notifications, whereas the burst's age is supplied by the fixture.
    let quiet = flush.wait(due);
    assert_eq!(quiet, crate::app::PTY_REDRAW_QUIESCENT);
    let mut wait = || {
        worker.wait_for_input(&receiver, &changes, quiet, &handles, &flush, || {
            panic!("early publication")
        })
    };
    assert_eq!(wait(), None, "return the burst credit");
    assert_eq!(wait(), Some(Err(crossbeam_channel::RecvTimeoutError::Timeout)));
    let wake = due + quiet;
    flush.on_quiet(&handles, wake, || worker.flush(&handles, || notices += 1));
    assert_eq!(notices, 2);
    let tail = pane.take_ready_view(requested).unwrap();
    assert_eq!(tail.output_generation, 4);
    assert_eq!(tail.payload.grid.row_at_abs(0).unwrap()[3].ch, 'd');
    flush.on_quiet(&handles, wake, || panic!("duplicate trailing flush"));
}

// An outstanding demand can win the select once but cannot mask the channel closing.
#[test]
fn disconnect_with_demand_hands_back_the_last_complete_batch() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    let mut flush = OutputFlush::new(1, &handles);
    super::super::spawn_pane_tests::worker_step(
        &handles,
        &mut flush,
        b"last",
        Instant::now(),
        &mut Vec::new(),
    );
    let (output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (_policy, changes) = crossbeam_channel::bounded(1);
    pane.request_view(requested);
    drop(output);
    let mut wait = || {
        worker.wait_for_input(&receiver, &changes, Duration::ZERO, &handles, &flush, || {
            panic!("pending batch")
        })
    };
    assert_eq!(wait().or_else(wait), Some(Err(crossbeam_channel::RecvTimeoutError::Disconnected)));
    flush.on_disconnect(|| worker.flush(&handles, || {}));
    worker.finish();
    assert!(!pane.service_local_view());
    assert_eq!(pane.take_ready_view(requested).unwrap().payload.grid.cursor().col, 4);
}

// Refusing the event releases only the outstanding token. A viewport change during
// the next notification must rearm the worker even without another PTY byte.
#[test]
fn refused_send_keeps_ready_credit_and_rearm_inside_notify_is_delivered() {
    let (mut pane, handles) = pane_and_worker_handles();
    let owner = super::super::spawn_pane_tests::echo_window();
    *pane.redraw_target.lock() = Some(owner);
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    pane.request_view(requested);
    let mut sends = 0;
    worker.service(&handles, || {
        handles.send_output_with(|window| {
            sends += 1;
            assert_eq!(window, owner);
            false
        })
    });
    assert_eq!(sends, 1);
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    assert!(pane.publication.has_ready());
    let next = ViewKey { layout_epoch: 2, ..requested };
    worker.flush(&handles, || {
        handles.send_output_with(|_| {
            sends += 1;
            assert_eq!(pane.take_ready_view(requested).unwrap().serial, 1);
            pane.request_view(next);
            true
        })
    });
    assert!(pane.output_outstanding.swap(false, Ordering::AcqRel));
    assert_eq!(worker.wakeups().len(), 1);
    worker.service(&handles, || {
        handles.send_output_with(|_| {
            sends += 1;
            true
        })
    });
    assert_eq!(sends, 3);
    assert!(pane.output_outstanding.load(Ordering::Acquire));
    let replacement = pane.take_ready_view(next).unwrap();
    assert_eq!(replacement.serial, 2);
    assert_eq!(replacement.output_generation, 0);
}

// Exercise the production select on an idle PTY, then a held update. A credit wake cannot
// bypass a pending flush, and a policy wake is not consumed as display demand.
#[test]
fn select_distinguishes_demand_policy_and_trailing_output() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    let (output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (policy, changes) = crossbeam_channel::bounded(1);
    let mut flush = OutputFlush::new(1, &handles);
    pane.request_view(requested);
    let mut notices = 0;
    let mut notify = || notices += 1;
    assert!(worker
        .wait_for_input(&receiver, &changes, Duration::ZERO, &handles, &flush, &mut notify)
        .is_none());
    let first = pane.take_ready_view(requested).unwrap();
    let now = Instant::now();
    super::super::spawn_pane_tests::worker_step(
        &handles,
        &mut flush,
        b"\x1b[?2026hpartial",
        now,
        &mut Vec::new(),
    );
    assert!(worker
        .wait_for_input(&receiver, &changes, Duration::ZERO, &handles, &flush, &mut notify)
        .is_none());
    assert!(pane.take_ready_view(requested).is_none());
    policy.try_send(3).unwrap();
    assert!(worker
        .wait_for_input(&receiver, &changes, Duration::ZERO, &handles, &flush, &mut notify)
        .is_none());
    output.try_send(7).unwrap();
    assert_eq!(
        worker.wait_for_input(&receiver, &changes, Duration::ZERO, &handles, &flush, &mut notify),
        Some(Ok(7))
    );
    assert_eq!(notices, 1);
    assert!(Arc::ptr_eq(&first, pane.committed_view(requested).unwrap()));
    flush.on_disconnect(|| worker.flush(&handles, || {}));
    assert_eq!(pane.take_ready_view(requested).unwrap().output_generation, 1);
}

// No PTY byte is needed for the first demand. Notification must see a complete replacement
// with both locks free, even though the pane's output generation is still zero.
#[test]
fn idle_demand_wakes_the_worker_and_publishes_before_notification() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    assert!(worker.wakeups().is_empty());
    pane.request_view(requested);
    crossbeam_channel::select! {
        recv(worker.wakeups()) -> wake => wake.unwrap(),
        default => panic!("demand was lost"),
    }
    let mut notified = false;
    worker.service(&handles, || {
        assert!(pane.parser.try_lock().is_some());
        assert!(pane.inline_images.try_lock().is_some());
        let ready = pane.take_ready_view(requested).unwrap();
        assert_eq!(ready.output_generation, 0);
        assert!(ready.payload.facts.cursor_visible());
        assert_eq!(ready.payload.grid.rows(), 24);
        notified = true;
    });
    assert!(notified);
    worker.service(&handles, || panic!("returned credit rebuilt idle output"));
    assert!(worker.wakeups().is_empty());
}

// A sixel forces a parser prefix and owes a cursor move. The snapshot must include the following
// text and final title after the store update, and must not escape during reply delivery.
#[test]
fn quiet_flush_captures_the_whole_batch_after_media_and_replies() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    pane.request_view(requested);
    pane.parser.lock().set_cell_pixel_size(10.0, 5.0);
    let mut flush = OutputFlush::new(1, &handles);
    let bytes = b"ab\x1bPq#1~~-~~\x1b\\\r\nX\x1b]2;complete\x07\x1b[6n";
    let now = Instant::now();
    flush.receive(bytes.len(), now);
    let mut replies = 0;
    process_pane_vt_batch_and_publish(
        &handles,
        bytes,
        None,
        &mut None,
        &mut flush.sync_latch,
        None,
        |_| {
            replies += 1;
            assert!(pane.parser.try_lock().is_some());
            assert!(pane.inline_images.try_lock().is_some());
            assert!(pane.take_ready_view(requested).is_none());
        },
    );
    assert_eq!(replies, 1);
    flush.after_batch(&handles, now, || panic!("a small batch must coalesce"));
    assert!(pane.take_ready_view(requested).is_none());
    flush.on_quiet(&handles, now, || worker.flush(&handles, || {}));
    let view = pane.take_ready_view(requested).unwrap();
    assert_eq!(view.output_generation, 1);
    assert_eq!(view.payload.facts.title(), Some("complete"));
    assert_eq!(view.payload.grid.row_at_abs(3).unwrap()[0].ch, 'X');
    let images = pane.inline_images.try_snapshot().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(Arc::strong_count(&images.images), 2, "store and draw only");
    let next = pane.inline_images.try_snapshot().unwrap();
    assert_eq!(next.revision, images.revision);
    assert!(Arc::ptr_eq(&next.images, &images.images));
}

// Each complete batch still wakes MCP; output/chrome delivery continues even without demand or
// while display credit is occupied. The last generation is served when that credit returns.
#[test]
fn flood_keeps_one_replacement_and_wakes_for_the_trailing_generation() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    let mut notifications = 0;
    let before = pane.change_signal.sequence();
    for generation in 1..=32 {
        if generation == 2 {
            pane.request_view(requested);
        }
        process_pane_vt_batch_and_publish(
            &handles,
            b"a",
            None,
            &mut None,
            &mut SyncLatch::default(),
            None,
            |_| {},
        );
        worker.flush(&handles, || notifications += 1);
        assert_eq!(pane.change_signal.sequence(), before + generation);
    }
    assert_eq!(notifications, 32);
    let old = pane.take_ready_view(requested).unwrap();
    assert_eq!(old.output_generation, 2);
    worker.wakeups().try_recv().unwrap();
    worker.service(&handles, || notifications += 1);
    assert_eq!(notifications, 33);
    let trailing = pane.take_ready_view(requested).unwrap();
    assert_eq!(trailing.output_generation, 32);
    assert_eq!(trailing.serial, old.serial + 1);
    assert_eq!(trailing.payload.grid.cursor().col, 32);
    assert_eq!(old.payload.grid.cursor().col, 2);
}

/// A worker holds the first eviction until adoption returns credit. The next publication
/// must account for both batches, including the batch that arrived with the slot occupied.
#[test]
fn worker_keeps_first_eviction_ready_then_rebases_through_the_trailing_batch() {
    let (mut pane, handles) = pane_and_worker_handles();
    {
        let mut parser = pane.parser.lock();
        parser.grid_mut().set_scrollback_limit(20);
        for _ in 0..20 {
            parser.grid_mut().scroll_up(1);
        }
        parser.advance(b"\x1b[24;1H");
    }
    pane.pin_viewport_top(Some(10));
    pane.activate_display();
    let key = pane.display_key();
    let demand = pane.publication.requested_view().unwrap();
    let mut worker = SnapshotWorker::start(&pane);
    for evicted in [5, 10] {
        process_pane_vt_batch_and_publish(
            &handles,
            b"\n\n\n\n\n",
            None,
            &mut None,
            &mut SyncLatch::default(),
            None,
            |_| {},
        );
        worker.flush(&handles, || {});
        assert_eq!(pane.parser.lock().grid().scrollback_evicted(), evicted);
        assert!(pane.publication.has_ready());
        assert!(pane.view_producer.is_empty());
        assert!(worker.wakeups().is_empty());
    }
    assert!(pane.adopt_display_view());
    let first = pane.display_view().unwrap().clone();
    assert_eq!((first.output_generation, first.payload.viewport_top_abs), (1, Some(5)));
    assert_eq!(first.payload.grid.scrollback_evicted(), 5);
    assert_eq!(worker.wakeups().len(), 1);
    worker.wakeups().try_recv().unwrap();
    let mut notified = false;
    worker.service(&handles, || notified = true);
    assert!(notified);
    assert!(pane.adopt_display_view());
    let second = pane.display_view().unwrap();
    assert_eq!((second.output_generation, second.payload.viewport_top_abs), (2, Some(0)));
    assert_eq!(second.payload.grid.scrollback_evicted(), 10);
    assert_eq!(second.serial, first.serial + 1);
    assert_eq!(second.key(), key);
    assert!(demand.ptr_eq(&pane.publication.requested_view().unwrap()));
    assert_eq!(worker.wakeups().len(), 1);
    worker.service(&handles, || panic!("duplicate trailing publication"));
    assert!(!pane.publication.has_ready());
    worker.finish();
}

// A busy parser leaves demand pending; a busy image store cannot prevent local capture.
#[test]
fn local_capture_retries_without_a_generation_change_and_stops_on_close() {
    let (mut pane, _) = pane_and_worker_handles();
    let requested = key(&pane);
    pane.request_view(requested);
    let parser = pane.parser.clone();
    let busy = parser.lock();
    assert!(!pane.service_local_view());
    drop(busy);
    let images = pane.inline_images.clone();
    let writing = images.lock();
    assert!(pane.service_local_view());
    drop(writing);
    assert!(!pane.service_local_view(), "the ready slot already owns this generation");
    let ready = pane.take_ready_view(requested).unwrap();
    assert_eq!(ready.output_generation, 0);
    assert!(Arc::ptr_eq(&ready, pane.committed_view(requested).unwrap()));
    pane.deactivate_view();
    assert!(pane.committed_view(requested).is_none());
    pane.request_view(requested);
    assert!(pane.service_local_view());
    pane.close_view();
    pane.request_view(requested);
    assert!(!pane.service_local_view());
    assert!(pane.take_ready_view(requested).is_none());
}

// A worker cannot race a local capture. At disconnect the original producer and serial transfer
// back before the exit event, including when the final batch was behind a ready replacement.
#[test]
fn disconnect_hands_the_final_generation_back_to_the_local_producer() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    pane.request_view(requested);
    assert!(!pane.service_local_view());
    worker.service(&handles, || {});
    let mut flush = OutputFlush::new(1, &handles);
    let now = Instant::now();
    super::super::spawn_pane_tests::worker_step(
        &handles,
        &mut flush,
        b"final",
        now,
        &mut Vec::new(),
    );
    flush.on_disconnect(|| worker.flush(&handles, || {}));
    worker.finish();
    let first = pane.take_ready_view(requested).unwrap();
    assert_eq!(first.output_generation, 0);
    assert!(pane.service_local_view());
    let last = pane.take_ready_view(requested).unwrap();
    assert_eq!(last.output_generation, 1);
    assert!(first.serial < last.serial);
    assert_eq!(last.payload.grid.row_at_abs(0).unwrap()[0].ch, 'f');
}

// The exit handler writes a local status line after the worker returns its endpoint. An older
// replacement must not consume the sole remaining redraw and strand that final generation.
#[test]
fn held_exit_status_supersedes_an_untaken_worker_publication() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    pane.request_view(requested);
    worker.service(&handles, || {});
    assert!(pane.publication.has_ready());
    worker.finish();
    crate::app::pane_exit::write_local_line(&pane.parser, "Exit");
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.service_local_view());
    let latest = pane.take_ready_view(requested).unwrap();
    assert_eq!(latest.output_generation, 1);
    assert_eq!(latest.payload.grid.row_at_abs(1).unwrap()[0].ch, 'E');
    assert!(!pane.service_local_view());
}

// An active pane may already have both a committed frame and an untaken worker replacement.
// Only local custody may reclaim the stale replacement, and only the UI take advances the commit.
#[test]
fn held_exit_status_keeps_the_active_commit_and_reclaims_only_stale_credit() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    let requested = key(&pane);
    pane.request_view(requested);
    worker.service(&handles, || {});
    let active = pane.take_ready_view(requested).unwrap();
    process_pane_vt_batch_and_publish(
        &handles,
        b"worker",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    worker.flush(&handles, || {});
    assert!(pane.publication.has_ready());
    assert!(!pane.service_local_view());
    worker.finish();
    assert!(!pane.service_local_view(), "equal generation preserves the ready view");
    assert!(pane.publication.has_ready());
    crate::app::pane_exit::write_local_line(&pane.parser, "Exit");
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.service_local_view());
    assert!(Arc::ptr_eq(&active, pane.committed_view(requested).unwrap()));
    let final_view = pane.take_ready_view(requested).unwrap();
    assert_eq!(final_view.serial, active.serial + 2);
    assert_eq!(final_view.output_generation, 2);
    assert_eq!(final_view.payload.grid.row_at_abs(0).unwrap()[0].ch, 'w');
    assert_eq!(final_view.payload.grid.row_at_abs(1).unwrap()[0].ch, 'E');
    assert!(pane.take_ready_view(requested).is_none());
}

// A producer resolves the anchor copied with demand rather than reading the UI's subsequent
// writes. The next staged view keeps its predecessor committed until the UI accepts it.
#[test]
fn viewport_request_and_anchor_are_one_immutable_projection() {
    let (mut pane, handles) = pane_and_worker_handles();
    let mut worker = SnapshotWorker::start(&pane);
    process_pane_vt_batch_and_publish(
        &handles,
        b"row\r\n".repeat(32),
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    pane.pin_viewport_top(Some(1));
    let first = key(&pane);
    pane.request_view(first);
    pane.pin_viewport_top(Some(3));
    worker.service(&handles, || {});
    let old = pane.take_ready_view(first).unwrap();
    assert_eq!(old.payload.grid.view_top_abs(), 1);
    assert_eq!(old.payload.viewport_top_abs, Some(1));
    assert_eq!(old.payload.viewport_anchor.write_generation(), first.viewport_write);
    let next = key(&pane);
    pane.request_view(next);
    assert!(Arc::ptr_eq(&old, pane.committed_view(first).unwrap()));
    worker.service(&handles, || {});
    assert_eq!(pane.take_ready_view(next).unwrap().payload.grid.view_top_abs(), 3);
}
