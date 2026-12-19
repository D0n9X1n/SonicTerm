//! Drive the worker's real single-credit endpoint through the event loop's output consumer.

use super::*;
use crate::app::{
    output_event::OutputEvent,
    redraw::{
        redraw_dispatch_tests::{at_ms, paced_owners, test_base},
        FrameSettlement, RedrawCause,
    },
    window_state::window_redraw_requests,
};

/// The headless seeder changes the active tab directly. Give it the same display ownership
/// and redraw target as a completed topology change before handing off the sole producer.
fn start(app: &mut App, owner: WindowId) -> (u64, PaneVtHandles, SnapshotWorker) {
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
    let pane = &window.panes[&pane_id];
    *pane.redraw_target.lock() = Some(owner);
    let handles = PaneVtHandles::from_pane_state(pane).with_pane_id(pane_id);
    (pane_id, handles, SnapshotWorker::start(pane))
}

/// Return only events that crossed the worker's actual coalescing token.
fn send(handles: &PaneVtHandles, pane_id: u64) -> Option<OutputEvent> {
    let mut event = None;
    handles.send_output_with(|window_id| {
        event = Some(OutputEvent::Pane { window_id, pane_id });
        true
    });
    event
}

/// A queued projection predates the synchronized update. Its slot must survive service one
/// nanosecond before the published deadline, then return credit at exactly that instant.
#[test]
fn event_clock_releases_pending_credit_at_the_published_sync_deadline() {
    use super::super::spawn_pane_tests::{published_deadline, worker_step};
    // Keep the worker's clock ahead of the host clock without waiting for a real timeout.
    let base = test_base() + Duration::from_secs(60);
    let (mut app, main, _) = paced_owners(base);
    let (pane_id, handles, mut worker) = start(&mut app, main);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let seed = pane.display_view().unwrap().clone();
    pane.display_changed();
    assert!(!pane.adopt_display_view());
    let key = pane.display_key();
    let mut events = Vec::new();
    worker.service(&handles, || events.extend(send(&handles, pane_id)));
    assert_eq!(events.len(), 1);
    let mut flush = OutputFlush::new(pane_id, &handles);
    let mut sends = Vec::new();
    worker_step(&handles, &mut flush, b"\x1b[?2026hA", base, &mut sends);
    let deadline = published_deadline(&handles);
    let early = deadline - Duration::from_nanos(1);
    worker_step(&handles, &mut flush, b"B", early, &mut sends);
    assert!(sends.is_empty());
    flush.on_quiet(&handles, early, || panic!("worker flushed before the deadline"));
    app.service_output_event(events[0], early);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(Arc::ptr_eq(&seed, pane.display_view().unwrap()));
    assert!(pane.publication.has_ready());
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    assert!(worker.wakeups().is_empty());
    // The timeout sends a new event even though the earlier projection holds the only slot.
    flush.on_quiet(&handles, deadline, || {
        worker.flush(&handles, || events.extend(send(&handles, pane_id)));
    });
    assert_eq!(events.len(), 2);
    assert!(read_published_sync(&handles.sync_word, &handles.sync_deadline_word).set);
    app.service_output_event(events[1], deadline);
    let pane = app.registry.pane(pane_id).unwrap();
    let released = pane.display_view().unwrap().clone();
    assert_eq!((released.key(), released.serial), (key, seed.serial + 1));
    assert_eq!(released.output_generation, 0);
    assert!(!pane.publication.has_ready());
    assert_eq!(worker.wakeups().len(), 1);
    worker.service(&handles, || events.extend(send(&handles, pane_id)));
    assert_eq!(events.len(), 3);
    app.service_output_event(events[2], deadline);
    let pane = app.registry.pane(pane_id).unwrap();
    let complete = pane.display_view().unwrap();
    assert_eq!((complete.output_generation, complete.serial), (2, released.serial + 1));
    assert!(complete.payload.facts.synchronized_output().set);
    let row = complete.payload.grid.row_at_abs(0).unwrap();
    assert_eq!((row[0].ch, row[1].ch), ('A', 'B'));
    assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    worker.service(&handles, || panic!("timeout returned duplicate credit"));
    worker.finish();
}

/// Dispatch with the App clock rather than an externally supplied event timestamp.
fn service_native_output(app: &mut App, event: OutputEvent) {
    app.service_output_event(event, None);
}

/// A quiet timeout can share the queued idle token. Its acknowledgement must free the
/// older slot so the worker can publish the complete update without another PTY byte.
#[test]
fn quiet_timeout_coalesced_before_ack_releases_the_worker_for_both_owners() {
    use super::super::spawn_pane_tests::{published_deadline, worker_step};
    use crate::app::redraw::redraw_dispatch_tests::paced_owners_in;

    struct AckClock {
        outstanding: Arc<AtomicBool>,
        deadline: Instant,
    }
    thread_local! {
        static CLOCK: std::cell::RefCell<Option<AckClock>> = const { std::cell::RefCell::new(None) };
    }
    struct RestoreClock(Option<AckClock>);
    // Lifecycle: release the pane token and restore any outer clock even on assertion failure.
    impl Drop for RestoreClock {
        fn drop(&mut self) {
            CLOCK.set(self.0.take());
        }
    }

    for is_child in [false, true] {
        let base = test_base() + Duration::from_secs(60);
        let app = App::new(Theme::default(), Config::default(), Keymap::default())
            .with_capture_staging_pool(sonicterm_vt::vt::CaptureStagingPool::new())
            .with_inline_media_pool(crate::app::media::InlineMediaPool::new());
        let (mut app, main, child) = paced_owners_in(app, base);
        let owner = if is_child { child } else { main };
        let (pane_id, handles, mut worker) = start(&mut app, owner);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let seed = pane.display_view().unwrap().clone();
        pane.display_changed();
        assert!(!pane.adopt_display_view());
        let key = pane.display_key();
        let mut events = Vec::new();
        worker.service(&handles, || events.extend(send(&handles, pane_id)));
        assert_eq!(events, [OutputEvent::Pane { window_id: owner, pane_id }]);
        assert!(pane.publication.has_ready());

        let mut flush = OutputFlush::new(pane_id, &handles);
        let mut sends = Vec::new();
        worker_step(&handles, &mut flush, b"\x1b[?2026hA", base, &mut sends);
        let deadline = published_deadline(&handles);
        let early = deadline - Duration::from_nanos(1);
        worker_step(&handles, &mut flush, b"B", early, &mut sends);
        assert!(sends.is_empty());
        flush.on_quiet(&handles, early, || panic!("premature timeout"));
        let mut timed_out = false;
        flush.on_quiet(&handles, deadline, || {
            worker.flush(&handles, || {
                timed_out = true;
                events.extend(send(&handles, pane_id));
            });
        });
        assert!(timed_out, "the timeout must attempt a send on the occupied token");
        assert!(!flush.pending);
        assert_eq!(events.len(), 1);
        assert!(handles.output_outstanding.load(Ordering::Acquire));
        assert!(worker.wakeups().is_empty());
        flush.on_quiet(&handles, deadline + Duration::from_secs(1), || panic!("duplicate timeout"));

        // The worker crossed the deadline between event entry and the acknowledgement.
        // The actual token selects the side of that boundary without a host-clock race.
        let _restore = RestoreClock(CLOCK.replace(Some(AckClock {
            outstanding: Arc::clone(&handles.output_outstanding),
            deadline,
        })));
        app.__test_set_dispatch_clock(|| {
            CLOCK.with_borrow(|clock| {
                let clock = clock.as_ref().unwrap();
                if clock.outstanding.load(Ordering::Acquire) {
                    clock.deadline - Duration::from_nanos(1)
                } else {
                    clock.deadline
                }
            })
        });
        service_native_output(&mut app, events[0]);
        let pane = app.registry.pane(pane_id).unwrap();
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert!(!pane.publication.has_ready(), "idle slot stranded for {owner:?}");
        let released = pane.display_view().unwrap();
        assert_eq!((released.key(), released.serial), (key, seed.serial + 1));
        assert_eq!(released.output_generation, 0);
        assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
        assert_eq!(worker.wakeups().len(), 1);
        worker.service(&handles, || events.extend(send(&handles, pane_id)));
        assert_eq!(events.len(), 2);
        assert_eq!(events[1], events[0]);
        service_native_output(&mut app, events[1]);
        let pane = app.registry.pane(pane_id).unwrap();
        let view = pane.display_view().unwrap();
        assert_eq!((view.key(), view.serial, view.output_generation), (key, seed.serial + 2, 2));
        assert!(view.payload.facts.synchronized_output().set);
        let row = view.payload.grid.row_at_abs(0).unwrap();
        assert_eq!((row[0].ch, row[1].ch), ('A', 'B'));
        assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert!(!pane.publication.has_ready());
        assert!(app.registry.windows[&owner].redraw.cause_pending(RedrawCause::Output));
        worker.service(&handles, || panic!("duplicate publication"));
        worker.finish();
    }
}

/// A reset flush must reach the UI even when an older ready slot delayed its capture. A
/// reset and reopen in one batch still earns a release, never a presentation acknowledgement.
#[test]
fn reset_flush_after_held_wake_adopts_the_complete_batch_without_settling_it() {
    use super::super::spawn_pane_tests::{published_deadline, worker_step};
    for reopen in [false, true] {
        let base = test_base() + Duration::from_secs(60);
        let (mut app, _, child) = paced_owners(base);
        let (pane_id, handles, mut worker) = start(&mut app, child);
        let seed = app.registry.pane(pane_id).unwrap().display_view().unwrap().clone();
        let mut events = Vec::new();
        let mut flush = OutputFlush::new(pane_id, &handles);
        let mut sends = Vec::new();
        worker_step(&handles, &mut flush, b"A", base, &mut sends);
        flush.on_quiet(&handles, at_ms(base, 4), || {
            worker.flush(&handles, || events.extend(send(&handles, pane_id)));
        });
        assert_eq!(events.len(), 1);
        worker_step(&handles, &mut flush, b"\x1b[?2026hB", at_ms(base, 5), &mut sends);
        assert!(sends.is_empty());
        let held_at = at_ms(base, 6);
        assert!(held_at < published_deadline(&handles));
        app.service_output_event(events[0], held_at);
        let pane = app.registry.pane(pane_id).unwrap();
        assert!(Arc::ptr_eq(&seed, pane.display_view().unwrap()));
        assert!(pane.publication.has_ready());
        assert!(worker.wakeups().is_empty());
        let reset_at = at_ms(base, 7);
        let batch: &[u8] = if reopen { b"C\x1b[?2026lD\x1b[?2026hE" } else { b"C\x1b[?2026lDE" };
        flush.receive(batch.len(), reset_at);
        publish_pane_vt_batch_with(
            &handles,
            batch,
            None,
            &mut None,
            &mut flush.sync_latch,
            |_| None,
            |_| {},
            || reset_at,
            |_| {},
        );
        flush.after_batch(&handles, reset_at, || {
            worker.flush(&handles, || events.extend(send(&handles, pane_id)));
        });
        assert_eq!(events.len(), 2);
        app.service_output_event(events[1], reset_at);
        let first = app.registry.pane(pane_id).unwrap().display_view().unwrap().clone();
        assert_eq!((first.output_generation, first.serial), (1, seed.serial + 1));
        assert_eq!(first.payload.grid.row_at_abs(0).unwrap()[1].ch, ' ');
        assert_eq!(worker.wakeups().len(), 1);
        worker.service(&handles, || events.extend(send(&handles, pane_id)));
        assert_eq!(events.len(), 3);
        app.service_output_event(events[2], reset_at);
        let pane = app.registry.pane(pane_id).unwrap();
        let view = pane.display_view().unwrap();
        assert_eq!((view.output_generation, view.serial), (3, first.serial + 1));
        let sync = view.payload.facts.synchronized_output();
        assert_eq!((sync.set, sync.resets), (reopen, 1));
        let row = view.payload.grid.row_at_abs(0).unwrap();
        assert_eq!(row.iter().take(5).map(|cell| cell.ch).collect::<String>(), "ABCDE");
        assert_eq!((pane.presented_sync_resets, pane.observed_output_generation), (0, 0));
        assert_eq!(pane.sync_resets.load(Ordering::Acquire), 1);
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert!(!pane.publication.has_ready());
        worker.service(&handles, || panic!("duplicate reset capture"));
        worker.finish();
    }
}

/// A new owner request during a hold supersedes the waiting projection. Its worker wake
/// cannot publish a prefix; only the subsequent reset may supply the new key's rows.
#[test]
fn newer_demand_wakes_during_sync_wait_for_the_complete_reset() {
    use super::super::spawn_pane_tests::worker_step;
    let base = test_base() + Duration::from_secs(60);
    let (mut app, main, _) = paced_owners(base);
    let (pane_id, handles, mut worker) = start(&mut app, main);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let seed = pane.display_view().unwrap().clone();
    pane.display_changed();
    assert!(!pane.adopt_display_view());
    let mut queued = None;
    worker.service(&handles, || queued = send(&handles, pane_id));
    let mut flush = OutputFlush::new(pane_id, &handles);
    let mut sends = Vec::new();
    worker_step(&handles, &mut flush, b"\x1b[?2026hA", base, &mut sends);
    app.service_output_event(queued.unwrap(), base);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    assert!(pane.publication.has_ready());
    let (_output, receiver) = crossbeam_channel::bounded::<u8>(1);
    let (_policy, policy) = crossbeam_channel::bounded(1);
    for _ in 0..2 {
        pane.display_changed();
        // Supersede demand at the same instant as the worker's hold, independent of host pauses.
        assert!(!pane.adopt_display_view_at(base));
        assert_eq!(worker.wakeups().len(), 1);
        let wake =
            worker.wait_for_input(&receiver, &policy, flush.wait(base), &handles, &flush, || {
                panic!("a demand wake published held output")
            });
        assert_eq!(wake, None);
        assert!(!pane.publication.has_ready());
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert!(Arc::ptr_eq(&seed, pane.display_view().unwrap()));
    }
    let key = pane.display_key();
    let reset_at = at_ms(base, 1);
    let batch = b"B\x1b[?2026l";
    flush.receive(batch.len(), reset_at);
    publish_pane_vt_batch_with(
        &handles,
        batch,
        None,
        &mut None,
        &mut flush.sync_latch,
        |_| None,
        |_| {},
        || reset_at,
        |_| {},
    );
    assert!(sends.is_empty());
    let mut reset = None;
    flush.after_batch(&handles, reset_at, || {
        worker.flush(&handles, || reset = send(&handles, pane_id));
    });
    app.service_output_event(reset.unwrap(), reset_at);
    let pane = app.registry.pane(pane_id).unwrap();
    let view = pane.display_view().unwrap();
    assert_eq!((view.key(), view.output_generation), (key, 2));
    let row = view.payload.grid.row_at_abs(0).unwrap();
    assert_eq!((row[0].ch, row[1].ch), ('A', 'B'));
    assert_eq!((pane.presented_sync_resets, pane.observed_output_generation), (0, 0));
    worker.finish();
}

/// A hidden worker's bell and command completion repaint only chrome. At the badge deadline
/// a visible idle publication can use the same chrome request without reviving the hidden pane.
#[test]
fn background_bell_and_badge_expiry_share_chrome_with_idle_adoption() {
    use sonicterm_ui::tabs::CommandStatus;
    let base = test_base();
    let (mut app, _, child) = paced_owners(base);
    let (active_id, handles, mut worker) = start(&mut app, child);
    let window = app.registry.windows.get_mut(&child).unwrap();
    window.alert_settings = Some(sonicterm_cfg::status_line::AlertsSettings::default());
    let hidden_id = window.tab_states[1].active_pane;
    let hidden = &window.panes[&hidden_id];
    assert!(hidden.display_view().is_none());
    *hidden.redraw_target.lock() = Some(child);
    let background = PaneVtHandles::from_pane_state(hidden).with_pane_id(hidden_id);
    let mut hidden_worker = SnapshotWorker::start(hidden);
    publish_pane_vt_batch_with(
        &background,
        b"\x07\x1b]133;C\x07\x1b]133;D;0\x07",
        None,
        &mut None,
        &mut SyncLatch::default(),
        |_| None,
        |_| {},
        || base,
        |_| {},
    );
    let mut event = None;
    hidden_worker.flush(&background, || event = send(&background, hidden_id));
    let requests = window_redraw_requests();
    app.service_output_event(event.unwrap(), base);
    let window = &app.registry.windows[&child];
    let tab = &window.tabs.tabs()[1];
    assert!(tab.marks.bell);
    let CommandStatus::Done { exit: Some(0), until } = tab.command else {
        panic!("worker command end must install a badge");
    };
    assert!(window.panes[&hidden_id].command_events.lock().is_empty());
    assert!(!window.panes[&hidden_id].output_outstanding.load(Ordering::Acquire));
    assert!(window.redraw.cause_pending(RedrawCause::Chrome));
    assert!(!window.redraw.cause_pending(RedrawCause::Output));
    assert!(!window.redraw.cause_pending(RedrawCause::Expose));
    assert_eq!(window_redraw_requests(), requests + 1);
    let frame = app.snapshot_window_redraw_at(child, base).unwrap();
    app.finish_window_redraw(child, &frame, FrameSettlement::Presented, base);
    let active = app.registry.pane_mut(active_id).unwrap();
    let seed = active.display_view().unwrap().clone();
    active.display_changed();
    assert!(!active.adopt_display_view());
    let mut idle = None;
    worker.service(&handles, || idle = send(&handles, active_id));
    app.service_output_event(idle.unwrap(), until);
    let window = &app.registry.windows[&child];
    let active = &window.panes[&active_id];
    let view = active.display_view().unwrap();
    assert_eq!((view.serial, view.output_generation), (seed.serial + 1, 0));
    assert_eq!(window.tabs.tabs()[1].command, CommandStatus::Idle);
    assert!(window.tabs.tabs()[1].marks.bell);
    assert!(window.redraw.cause_pending(RedrawCause::Chrome));
    assert!(!window.redraw.cause_pending(RedrawCause::Expose));
    assert!(!window.redraw.cause_pending(RedrawCause::Output));
    assert_eq!(window_redraw_requests(), requests + 2);
    let hidden = &window.panes[&hidden_id];
    assert!(hidden.display_view().is_none());
    assert!(hidden.publication.requested_view().is_none());
    assert!(!hidden.publication.has_ready());
    hidden_worker.finish();
    worker.finish();
}

/// An input request already in flight and a newer parsed batch cannot suppress the first
/// ready view. The worker alone can publish the trailing batch once its credit returns.
#[cfg(any(windows, unix))]
#[test]
fn input_and_busy_live_resources_do_not_delay_worker_adoption() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child_role in [false, true] {
        let base = test_base();
        let (mut app, main, child) = paced_owners(base);
        let owner = if child_role { child } else { main };
        let (pane_id, handles, mut worker) = start(&mut app, owner);
        let seed = app.registry.pane(pane_id).unwrap().display_view().unwrap().clone();
        app.request_owner_redraw(owner, RedrawCause::Input);
        let requests = window_redraw_requests();
        let mut events = Vec::new();
        for bytes in [b"a", b"b"] {
            process_pane_vt_batch_and_publish(
                &handles,
                bytes,
                None,
                &mut None,
                &mut SyncLatch::default(),
                None,
                |_| {},
            );
            worker.flush(&handles, || events.extend(send(&handles, pane_id)));
        }
        assert_eq!(events.len(), 1);
        assert!(worker.wakeups().is_empty());
        let parser = handles.parser.lock();
        let media = handles.inline_images.lock();
        app.service_output_event(events[0], base);
        let window = &app.registry.windows[&owner];
        let pane = &window.panes[&pane_id];
        let first = pane.display_view().unwrap().clone();
        assert_eq!((first.key(), first.serial), (seed.key(), seed.serial + 1));
        assert_eq!(first.output_generation, 1);
        assert_eq!(first.payload.grid.row_at_abs(0).unwrap()[1].ch, ' ');
        assert_eq!(pane.output_generation.load(Ordering::Acquire), 2);
        assert_eq!(pane.observed_output_generation, 0);
        assert!(window.redraw.input_pending());
        assert!(window.redraw.cause_pending(RedrawCause::Output));
        assert_eq!(window_redraw_requests(), requests);
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert!(!pane.publication.has_ready());
        assert_eq!(worker.wakeups().len(), 1);
        drop(media);
        drop(parser);
        worker.service(&handles, || events.extend(send(&handles, pane_id)));
        assert_eq!(events.len(), 2);
        app.service_output_event(events[1], base);
        let pane = app.registry.pane(pane_id).unwrap();
        let last = pane.display_view().unwrap();
        assert_eq!((last.serial, last.output_generation), (first.serial + 1, 2));
        assert_eq!(last.payload.grid.row_at_abs(0).unwrap()[1].ch, 'b');
        assert_eq!(pane.observed_output_generation, 0);
        worker.service(&handles, || panic!("duplicate credit"));
        assert!(worker.wakeups().is_empty());
        worker.finish();
    }
}

/// Sharing the streaming timer suppresses a native ask, not adoption. The deadline and
/// observed generation stay unchanged until a real presentation settles them.
#[test]
fn streaming_deadline_carries_an_already_adopted_replacement() {
    let base = test_base();
    let (mut app, _, child) = paced_owners(base);
    let (pane_id, handles, mut worker) = start(&mut app, child);
    let first = app.snapshot_window_redraw_at(child, base).unwrap();
    app.finish_window_redraw(child, &first, FrameSettlement::Presented, base);
    let requests = window_redraw_requests();
    for generation in [1, 2] {
        let now = at_ms(base, generation);
        process_pane_vt_batch_and_publish(
            &handles,
            b"x",
            None,
            &mut None,
            &mut SyncLatch::default(),
            None,
            |_| {},
        );
        worker.flush(&handles, || app.service_output_event(send(&handles, pane_id).unwrap(), now));
        if generation == 1 {
            assert!(!app.begin_window_redraw(child, now));
            app.redraw_due = app.frame_due_work_at(now);
        }
        assert_eq!(window_redraw_requests(), requests + 1);
    }
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!(pane.display_view().unwrap().output_generation, 2);
    assert_eq!(pane.observed_output_generation, 0);
    app.service_redraw_due(at_ms(base, 10));
    assert_eq!(window_redraw_requests(), requests + 2);
    worker.finish();
}

/// A queued idle notification names the pane, not an obsolete geometry. Supersession may
/// leave either an empty slot or a new publication coalesced into that notification.
#[test]
fn old_idle_wake_accepts_only_the_current_geometry_once() {
    for coalesced in [false, true] {
        let base = test_base();
        let (mut app, main, _) = paced_owners(base);
        let (pane_id, handles, mut worker) = start(&mut app, main);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let seed = pane.display_view().unwrap().clone();
        let mut events = Vec::new();
        for cols in [60, 40] {
            handles.parser.lock().resize(cols, 12);
            pane.resize_pty(pane_id, cols, 12);
            assert!(!pane.adopt_display_view());
            assert!(!pane.publication.has_ready());
            if cols == 60 || coalesced {
                worker.service(&handles, || events.extend(send(&handles, pane_id)));
                assert!(pane.publication.has_ready());
            }
        }
        let key = pane.display_key();
        assert_eq!(events.len(), 1);
        let requests = window_redraw_requests();
        app.service_output_event(events[0], base);
        if !coalesced {
            assert!(Arc::ptr_eq(
                &seed,
                app.registry.pane(pane_id).unwrap().display_view().unwrap()
            ));
            assert_eq!(window_redraw_requests(), requests);
            worker.service(&handles, || events.extend(send(&handles, pane_id)));
            assert_eq!(events.len(), 2);
            app.service_output_event(events[1], base);
        }
        let pane = app.registry.pane(pane_id).unwrap();
        let view = pane.display_view().unwrap();
        assert_eq!((view.key(), view.serial), (key, seed.serial + 2));
        assert_eq!(view.payload.grid.cols(), 40);
        assert_eq!(view.output_generation, 0);
        assert_eq!(pane.observed_output_generation, 0);
        assert_eq!(window_redraw_requests(), requests + 1);
        assert!(!pane.publication.has_ready());
        worker.service(&handles, || panic!("idle capture repeated"));
        worker.finish();
    }
}

/// A queued idle wake cannot reactivate a hidden or zoomed-away pane. Once visible, the
/// worker must receive fresh demand and the same output generation becomes drawable again.
#[test]
fn queued_worker_wake_cannot_revive_suppressed_panes() {
    for mode in ["hidden", "native", "backend", "tab", "zoom"] {
        let base = test_base();
        let (mut app, main, child) = paced_owners(base);
        let owner = if mode == "hidden" { main } else { child };
        let (pane_id, handles, mut worker) = start(&mut app, owner);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let seed = pane.display_view().unwrap().serial;
        pane.display_changed();
        assert!(!pane.adopt_display_view());
        let mut queued = None;
        worker.service(&handles, || queued = send(&handles, pane_id));
        assert!(app.registry.pane(pane_id).unwrap().publication.has_ready());
        match mode {
            "hidden" => app.hide_main_window(),
            "native" => app.handle_window_occlusion(owner, true),
            "backend" => {
                let frame = app.snapshot_window_redraw(owner).unwrap();
                app.complete_window_redraw(
                    owner,
                    &frame,
                    FrameSettlement::SurfaceRetry(
                        sonicterm_gpu::core::SurfaceRetryReason::Occluded,
                    ),
                );
            }
            "tab" => assert!(app.__test_invoke_activate_tab_in_child(owner, 1)),
            "zoom" => {
                assert!(app.__test_child_split_active_right(owner));
                assert!(app.__test_invoke_toggle_active_pane_zoom_in_child(owner));
            }
            _ => unreachable!(),
        }
        let causes = app.registry.windows[&owner].redraw.snapshot();
        app.service_output_event(queued.unwrap(), base);
        let pane = app.registry.pane(pane_id).unwrap();
        assert!(!pane.output_outstanding.load(Ordering::Acquire));
        assert!(pane.display_view().is_none(), "{mode}");
        assert!(!pane.publication.has_ready());
        assert!(pane.publication.requested_view().is_none());
        assert_eq!(app.registry.windows[&owner].redraw.snapshot(), causes);
        match mode {
            "hidden" => app.show_main_window(),
            "native" | "backend" => app.handle_window_occlusion(owner, false),
            "tab" => assert!(app.__test_invoke_activate_tab_in_child(owner, 0)),
            "zoom" => assert!(app.__test_invoke_toggle_active_pane_zoom_in_child(owner)),
            _ => unreachable!(),
        }
        let mut fresh = None;
        worker.service(&handles, || fresh = send(&handles, pane_id));
        app.service_output_event(fresh.unwrap(), base);
        let pane = app.registry.pane(pane_id).unwrap();
        let view = pane.display_view().unwrap_or_else(|| panic!("missing restored {mode} view"));
        assert_eq!(view.key(), pane.display_key());
        assert!(view.serial > seed);
        assert_eq!(view.output_generation, 0);
        worker.finish();
    }
}

/// The old window's queued event can carry replacement demand after transfer, but never
/// a publication from the old epoch. Only the destination receives the redraw cause.
#[test]
fn queued_source_wake_adopts_the_transferred_owner_epoch() {
    let base = test_base();
    let (mut app, main, child) = paced_owners(base);
    let (pane_id, handles, mut worker) = start(&mut app, main);
    let old = app.registry.pane(pane_id).unwrap().display_key();
    process_pane_vt_batch_and_publish(
        &handles,
        b"move",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    let mut events = Vec::new();
    worker.flush(&handles, || events.extend(send(&handles, pane_id)));
    assert!(app.__test_set_child_pane_viewport(
        child,
        sonicterm_ui::pane::Rect::new(0., 0., 800., 480.),
        10.,
        20.,
    ));
    app.transfer_tab(None, 0, Some(child), 2).unwrap();
    let pane = app.registry.pane(pane_id).unwrap();
    let current = pane.display_key();
    assert_ne!(old.owner_epoch, current.owner_epoch);
    assert!(!pane.publication.has_ready());
    assert!(pane.display_view().is_none());
    worker.service(&handles, || events.extend(send(&handles, pane_id)));
    assert_eq!(events, [OutputEvent::Pane { window_id: main, pane_id }]);
    let source = app.registry.windows[&main].redraw.snapshot();
    app.service_output_event(events[0], base);
    let pane = &app.registry.windows[&child].panes[&pane_id];
    assert_eq!(pane.display_view().unwrap().key(), current);
    assert_eq!(pane.observed_output_generation, 0);
    assert_eq!(app.registry.windows[&main].redraw.snapshot(), source);
    assert!(app.registry.windows[&child].redraw.cause_pending(RedrawCause::Output));
    worker.finish();
}

// A resize forces one compatible frame through a hold. Returning credit for that
// projection must not release subsequent bytes from the same synchronized update.
#[test]
fn changed_surface_during_sync_publishes_one_replacement_for_the_resize() {
    use super::super::spawn_pane_tests::worker_step;
    for local in [false, true] {
        let base = test_base() + Duration::from_secs(60);
        let (mut app, main, _) = paced_owners(base);
        let (pane_id, handles, worker) = start(&mut app, main);
        let mut flush = OutputFlush::new(pane_id, &handles);
        let mut sends = Vec::new();
        worker_step(&handles, &mut flush, b"\x1b[?2026hA", base, &mut sends);
        let mut worker = if local {
            worker.finish();
            None
        } else {
            Some(worker)
        };
        let window = app.registry.windows.get_mut(&main).unwrap();
        window.redraw.last_present = Some(base);
        window.redraw.resize_pending = true;
        let pane = &window.panes[&pane_id];
        pane.parser.lock().resize(43, 12);
        pane.resize_pty(pane_id, 43, 12);
        window.adopt_display_changes();
        let (_output, receiver) = crossbeam_channel::bounded::<u8>(1);
        let (_policy, policy) = crossbeam_channel::bounded(1);
        if let Some(worker) = worker.as_mut() {
            let mut event = None;
            assert_eq!(
                worker.wait_for_input(
                    &receiver,
                    &policy,
                    flush.wait(base),
                    &handles,
                    &flush,
                    || event = send(&handles, pane_id)
                ),
                None
            );
            app.service_output_event(event.expect("resize publication"), base);
        }
        let window = app.registry.windows.get_mut(&main).unwrap();
        let pane = &window.panes[&pane_id];
        let view = pane.display_view().unwrap().clone();
        assert_eq!(view.key(), pane.display_key());
        assert_eq!(view.payload.grid.cols(), 43);
        assert!(view.payload.facts.synchronized_output().set);
        assert!(window.redraw.resize_pending);
        window.redraw.resize_pending = false;
        assert!(window.sync_defers(base));
        worker_step(&handles, &mut flush, b"B", base, &mut sends);
        if let Some(mut worker) = worker {
            assert_eq!(
                worker.wait_for_input(
                    &receiver,
                    &policy,
                    flush.wait(base),
                    &handles,
                    &flush,
                    || panic!("credit cannot release another prefix")
                ),
                None
            );
            worker.finish();
        }
        let pane = window.panes.get_mut(&pane_id).unwrap();
        assert!(!pane.adopt_display_view_at(base));
        assert!(!pane.publication.has_ready());
        assert!(Arc::ptr_eq(pane.display_view().unwrap(), &view));
        assert!(sends.is_empty());
    }
}
