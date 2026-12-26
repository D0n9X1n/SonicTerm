use std::sync::atomic::Ordering;

use super::*;
use crate::app::redraw::{FrameSettlement, RedrawCause};

/// A main window plus a visible child window whose tab 0 is active and tab 1 is in the background.
fn owners() -> (App, WindowId, WindowId) {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child", "background"]);
    let window = app.registry.windows.get_mut(&child).unwrap();
    window.tabs.activate(0);
    // Direct activation bypasses topology completion; match the visible tab's display ownership.
    window.reconcile_display_views();
    (app, main, child)
}

/// Native redraw asks made so far on this test thread.
fn native_requests() -> u64 {
    crate::app::window_state::window_redraw_requests()
}

/// The pane shown by tab `tab_index` of window `id`.
fn tab_pane(app: &App, id: WindowId, tab_index: usize) -> u64 {
    app.registry.windows[&id].tab_states[tab_index].active_pane
}

/// Parse `bytes` as the pane's VT worker would: publish the batch and bump its output generation.
fn worker_batch(app: &App, id: WindowId, pane_id: u64, bytes: &[u8]) -> Vec<Vec<u8>> {
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(
        &app.registry.windows[&id].panes[&pane_id],
    );
    let mut replies = Vec::new();
    crate::app::spawn_pane::process_pane_vt_batch_and_publish(
        &handles,
        bytes,
        None,
        &mut None,
        &mut crate::app::spawn_pane::SyncLatch::default(),
        None,
        |reply| replies.push(reply),
    );
    replies
}

/// Flush the pane's output as its worker does; returns the windows it queued an event for.
fn worker_flush(app: &App, id: WindowId, pane_id: u64) -> Vec<WindowId> {
    let pane = &app.registry.windows[&id].panes[&pane_id];
    let mut queued = Vec::new();
    crate::app::spawn_pane::send_output_redraw(
        &pane.redraw_target,
        &pane.output_outstanding,
        None,
        Instant::now,
        |window| {
            queued.push(window);
            true
        },
    );
    queued
}

/// Settle one frame of `id` as a presented redraw would, acknowledging its pane generations.
fn present(app: &mut App, id: WindowId) {
    let snapshot = app.snapshot_window_redraw(id).unwrap();
    app.finish_window_redraw(id, &snapshot, FrameSettlement::Presented, Instant::now());
}

#[test]
fn a_deferred_flush_requires_a_live_matching_wake_and_no_other_work() {
    // Change one condition on a streaming-deferred child. A sibling's deadline, a
    // stale one, or new policy work cannot stand in for this owner's next request.
    use crate::app::redraw::redraw_dispatch_tests::{at_ms, paced_owners, test_base};
    use crate::app::redraw::DueCause;
    for case in [
        "missing",
        "sibling",
        "stale",
        "elapsed",
        "input",
        "topology",
        "visibility",
        "recovery",
        "resize",
        "surface",
        "transfer",
        "explicit",
        "bell",
        "reset",
        "sync",
        "retry",
    ] {
        let base = test_base();
        let (mut app, main, child) = paced_owners(base);
        let snapshot = app.snapshot_window_redraw_at(child, base).unwrap();
        app.finish_window_redraw(child, &snapshot, FrameSettlement::Presented, base);
        let active = tab_pane(&app, child, 0);
        let hidden = tab_pane(&app, child, 1);
        let mut event = OutputEvent::Pane { window_id: child, pane_id: active };
        let early = at_ms(base, 1);
        assert_eq!(app.__test_publish_pane_output(child, active, b"x"), [child]);
        app.service_output_event(event, early);
        assert!(!app.begin_window_redraw(child, early));
        app.redraw_due = app.frame_due_work_at(early);
        let wake = app
            .redraw_due
            .iter_mut()
            .find(|work| work.owner == Some(child) && work.cause == DueCause::Frame)
            .unwrap();
        let mut now = at_ms(base, 2);
        let window = app.registry.windows.get_mut(&child).unwrap();
        match case {
            "missing" => app.redraw_due.clear(),
            "sibling" => wake.owner = Some(main),
            "stale" => wake.deadline = at_ms(base, 11),
            "elapsed" => now = wake.deadline,
            "input" => window.mark_redraw(RedrawCause::Input),
            "topology" => window.mark_redraw(RedrawCause::Topology),
            "visibility" => window.invalidate_visibility_frame(),
            "recovery" => window.mark_redraw(RedrawCause::DeviceRecovered),
            "resize" => window.redraw.resize_pending = true,
            "surface" => window.redraw.surface_recovery_pending = true,
            "transfer" => event = OutputEvent::Pane { window_id: main, pane_id: active },
            "explicit" => event = OutputEvent::Explicit(child),
            "bell" => {
                window.alert_settings = Some(sonicterm_cfg::status_line::AlertsSettings::default());
                worker_batch(&app, child, hidden, b"\x07");
                event = OutputEvent::Pane { window_id: child, pane_id: hidden };
            }
            "reset" => {
                worker_batch(&app, child, active, b"\x1b[?2026htext\x1b[?2026l");
            }
            "sync" => {
                worker_batch(&app, child, active, b"\x1b[?2026h");
            }
            "retry" => window.retry_not_before = Some(at_ms(base, 5)),
            _ => unreachable!(),
        }
        let before = native_requests();
        app.service_output_event(event, now);
        assert_eq!(native_requests(), before + 1, "{case}");
        assert!(app.registry.windows[&child].redraw.request_in_flight, "{case}");
        assert!(!app.registry.windows[&main].redraw.request_in_flight);
    }
}

/// A title change, a bell and a reply-only batch in the active tab each advance the visible
/// generation, so servicing the pane's output event requests one frame for each.
#[test]
fn active_tab_title_bell_and_reply_only_output_each_request_a_frame() {
    for (name, bytes) in
        [("title", &b"\x1b]2;fresh title\x07"[..]), ("bell", b"\x07"), ("reply only", b"\x1b[c")]
    {
        let (mut app, _, child) = owners();
        let pane = tab_pane(&app, child, 0);
        *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
        let replies = worker_batch(&app, child, pane, bytes);
        if name == "reply only" {
            assert!(!replies.is_empty(), "the DA1 query produces a reply");
        }
        assert_eq!(worker_flush(&app, child, pane), [child], "{name}");
        let before = native_requests();
        app.service_output_event(
            OutputEvent::Pane { window_id: child, pane_id: pane },
            Instant::now(),
        );
        assert_eq!(native_requests() - before, 1, "{name}");
        assert!(app.registry.windows[&child].redraw.request_in_flight, "{name}");
    }
}

/// Output that lands in a background tab is kept in the grid and its OSC title in the parser;
/// switching to that tab marks a topology cause, and the frame the child redraw assembles shows
/// both. A headless app has no renderer, where the child redraw returns before it collects, so
/// this follows the same production steps up to glyph emission: visible-frame sources, collection,
/// viewport reconciliation, the title refresh on the window's own tab bar, and `PaneRender`s.
#[test]
fn switching_to_a_background_tab_shows_its_latest_output_and_title() {
    use std::collections::{BTreeSet, HashMap};
    let (mut app, _, child) = owners();
    let pane = tab_pane(&app, child, 1);
    *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
    worker_batch(&app, child, pane, b"\x1b]2;background title\x07latest line");
    worker_flush(&app, child, pane);
    app.service_output_event(OutputEvent::Pane { window_id: child, pane_id: pane }, Instant::now());
    // Clean before the switch, so the dirt the frame reads below is the switch's own.
    app.registry.windows[&child].panes[&pane].parser.lock().grid_mut().clear_dirty();
    let topology = app.registry.windows[&child].redraw.cause_generation(RedrawCause::Topology);

    assert!(app.__test_invoke_activate_tab_in_child(child, 1));
    assert!(app.registry.windows[&child].redraw.cause_generation(RedrawCause::Topology) > topology);

    let rect = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
    let sources = app.child_visible_frame_sources(child, rect).expect("valid owner");
    assert_eq!((sources.tab_index, sources.active_id()), (1, pane));
    let crate::app::visible_frame::HeldVisibleFrame { snapshot, mut guards, mut images, .. } =
        sources.try_collect(|| app.snapshot_window_redraw(child)).expect("uncontended");
    let window = app.registry.windows.get_mut(&child).unwrap();
    let viewports = sources.reconcile_viewports(&mut window.panes, &guards).expect("owner");
    crate::app::refresh_active_tab_title(
        &mut window.tabs,
        pane,
        &window.panes[&pane],
        &guards[sources.active_pos].1,
        sources.tab_index,
    );
    assert!(window.tabs.active().unwrap().title.contains("background title"));
    let renders = crate::app::visible_frame::pane_renders(
        &mut guards,
        &mut images,
        &viewports,
        pane,
        &BTreeSet::new(),
        &HashMap::new(),
    );
    let render = renders.iter().find(|render| render.id == pane).expect("switched-to pane");
    assert!(render.is_active);
    assert!(render.grid.dirty_count() > 0, "the switch dirtied the pane the frame redraws");
    let row: String = render.grid.row_at_abs(0).unwrap().iter().map(|cell| cell.ch).collect();
    assert!(row.starts_with("latest line"), "{row:?}");
    drop(renders);
    drop(guards);
    app.finish_window_redraw(
        child,
        &snapshot.expect("snapshot"),
        FrameSettlement::Presented,
        Instant::now(),
    );
    let state = &app.registry.windows[&child].panes[&pane];
    assert_eq!(state.observed_output_generation, state.output_generation.load(Ordering::Acquire));
}

/// The public hooks the Windows real-renderer test drives: tab panes in tab order, a worker-style
/// publish that queues one event and coalesces the next until it is serviced, and the active
/// tab's title as the redraw path leaves it.
#[test]
fn public_output_hooks_imitate_the_worker_and_read_the_active_title() {
    let (mut app, _, child) = owners();
    let panes = app.__test_window_tab_panes(child).unwrap();
    assert_eq!(panes, [tab_pane(&app, child, 0), tab_pane(&app, child, 1)]);
    assert_eq!(app.__test_publish_pane_output(child, panes[1], b"x"), [child]);
    assert!(app.__test_publish_pane_output(child, panes[1], b"y").is_empty(), "coalesced");
    assert_eq!(
        app.registry.windows[&child].panes[&panes[1]].output_generation.load(Ordering::Acquire),
        2
    );
    app.service_output_event(
        OutputEvent::Pane { window_id: child, pane_id: panes[1] },
        Instant::now(),
    );
    assert_eq!(app.__test_publish_pane_output(child, panes[1], b"z"), [child], "acknowledged");
    assert!(app.__test_publish_pane_output(child, 0, b"z").is_empty(), "no such pane");
    assert_eq!(
        app.__test_window_active_tab_title(child),
        app.registry.windows[&child].tabs.active().map(|tab| tab.title.clone())
    );
}

/// The worker's token swap may come before or after the event loop's acknowledgement; either way
/// the queued or a fresh event is serviced after the generation was bumped, and the latest
/// generation is shown.
#[test]
fn both_orders_of_worker_swap_and_acknowledgement_show_the_latest_output() {
    for swap_before_acknowledgement in [true, false] {
        let (mut app, _, child) = owners();
        let pane = tab_pane(&app, child, 0);
        *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
        worker_batch(&app, child, pane, b"first");
        assert_eq!(worker_flush(&app, child, pane), [child]);
        let event = OutputEvent::Pane { window_id: child, pane_id: pane };
        if swap_before_acknowledgement {
            worker_batch(&app, child, pane, b"second");
            assert!(worker_flush(&app, child, pane).is_empty(), "coalesced into the queued event");
            app.service_output_event(event, Instant::now());
        } else {
            app.service_output_event(event, Instant::now());
            present(&mut app, child);
            worker_batch(&app, child, pane, b"second");
            assert_eq!(worker_flush(&app, child, pane), [child], "the acknowledged token sends");
            app.service_output_event(event, Instant::now());
        }
        assert!(
            app.registry.windows[&child].redraw.request_in_flight,
            "the latest output requests a frame"
        );
        present(&mut app, child);
        let window = &app.registry.windows[&child];
        let latest = window.panes[&pane].output_generation.load(Ordering::Acquire);
        assert_eq!(latest, 2);
        assert_eq!(window.panes[&pane].observed_output_generation, latest);
        assert!(!window.panes[&pane].output_outstanding.load(Ordering::Acquire));
    }
}

// A ready projection can coalesce into a queued event without any output-generation change.
// The acknowledgement must still find it, but a hidden tab cannot request a visible frame.
#[test]
fn coalesced_idle_view_is_rechecked_after_acknowledgement() {
    for tab in [0, 1] {
        let (mut app, _, child) = owners();
        let pane_id = tab_pane(&app, child, tab);
        let pane = app.registry.windows.get_mut(&child).unwrap().panes.get_mut(&pane_id).unwrap();
        *pane.redraw_target.lock() = Some(child);
        // Stage a fresh view even when the visible tab already holds a seed.
        pane.display_changed();
        let requested = pane.display_key();
        pane.request_view(requested);
        assert_eq!(worker_flush(&app, child, pane_id), [child]);
        let pane = app.registry.windows.get_mut(&child).unwrap().panes.get_mut(&pane_id).unwrap();
        assert!(pane.service_local_view());
        assert!(worker_flush(&app, child, pane_id).is_empty());
        app.service_output_event(OutputEvent::Pane { window_id: child, pane_id }, Instant::now());
        let window = &app.registry.windows[&child];
        assert!(!window.panes[&pane_id].output_outstanding.load(Ordering::Acquire));
        assert_eq!(window.redraw.request_in_flight, tab == 0);
        let pane = &window.panes[&pane_id];
        assert_eq!(pane.display_view().map(|view| view.key()), (tab == 0).then_some(requested));
        assert_eq!(pane.publication.has_ready(), tab != 0);
        assert_eq!(pane.observed_output_generation, 0);
        assert_eq!(window.redraw.cause_pending(RedrawCause::Expose), tab == 0);
        assert!(!window.redraw.cause_pending(RedrawCause::Output));
        assert!(!window.redraw.cause_pending(RedrawCause::Chrome));
    }
}

/// A bare flush must not initiate a local capture. A deliberate miss arms the release ticket
/// as a positive control, so a needless try-lock cannot pass simply by leaving the old view.
#[test]
fn no_ready_slot_neither_recaptures_nor_arms_local_retry() {
    let (mut app, main, _) = owners();
    let pane_id = tab_pane(&app, main, 0);
    assert_eq!(app.__test_publish_pane_output(main, pane_id, b"pending"), [main]);
    let pane = app.registry.pane(pane_id).unwrap();
    let old = pane.display_view().unwrap().clone();
    let parser = pane.parser.clone();
    let busy = parser.lock();
    assert!(!pane.publication.has_ready());
    service(&mut app, main, pane_id);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    assert!(Arc::ptr_eq(&old, pane.display_view().unwrap()));
    pane.change_signal.reader_released(|_| panic!("empty slot armed local capture"));
    assert!(!pane.adopt_display_view());
    drop(busy);
    let mut armed = false;
    pane.change_signal.reader_released(|_| {
        armed = true;
        false
    });
    assert!(armed);
    assert!(pane.adopt_display_view());
    assert!(app.registry.windows[&main].redraw.cause_pending(RedrawCause::Output));
}

/// An idle geometry publication needs a repaint, not a PTY output or echo request. Explicit
/// harness redraws are independent and cannot consume the pending pane token or publication.
#[test]
fn idle_geometry_adoption_never_credits_an_echo_check() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.force_frame_counters_on().unwrap();
    let pane_id = app.__test_seed_counting_tab("idle");
    let main = app.registry.main_window_id.unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    *pane.redraw_target.lock() = Some(main);
    let before = pane.display_view().unwrap().clone();
    pane.parser.lock().resize(40, 12);
    pane.resize_pty(pane_id, 40, 12);
    pane.request_view(pane.display_key());
    assert!(pane.service_local_view());
    assert_eq!(worker_flush(&app, main, pane_id), [main]);
    // Expiry exercises command maintenance without generating PTY bytes or consuming the
    // queued pane publication. Explicit requests always mark Output, even with no output.
    use sonicterm_ui::tabs::CommandStatus;
    let until = Instant::now();
    app.main_mut()
        .unwrap()
        .tabs
        .set_command_status(0, CommandStatus::Done { exit: Some(0), until });
    let requests = native_requests();
    app.service_output_event(OutputEvent::Explicit(main), until);
    let window = &app.registry.windows[&main];
    assert_eq!(window.tabs.tabs()[0].command, CommandStatus::Idle);
    assert!(window.redraw.cause_pending(RedrawCause::Chrome));
    assert!(window.redraw.cause_pending(RedrawCause::Output));
    assert!(!window.redraw.cause_pending(RedrawCause::Expose));
    assert!(window.redraw.request_in_flight);
    assert_eq!(native_requests(), requests + 1);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(pane.output_outstanding.load(Ordering::Acquire));
    assert!(pane.publication.has_ready());
    assert!(Arc::ptr_eq(&before, pane.display_view().unwrap()));
    present(&mut app, main);
    let target = EchoWatchTarget {
        abs_row: 0,
        col: 1,
        character: 'a',
        identity: EchoRowIdentity::default(),
    };
    let ArmOutcome::Armed(token) = app.arm_echo_watch(pane_id, target) else {
        panic!("counting pane must arm");
    };
    let requests = native_requests();
    service(&mut app, main, pane_id);
    let pane = app.registry.pane(pane_id).unwrap();
    let after = pane.display_view().unwrap();
    assert_eq!(after.key(), pane.display_key());
    assert_eq!(after.serial, before.serial + 1);
    assert_eq!((after.payload.grid.cols(), after.payload.grid.rows()), (40, 12));
    assert_eq!(after.output_generation, before.output_generation);
    assert_eq!(native_requests(), requests + 1);
    let redraw = &app.registry.windows[&main].redraw;
    assert!(redraw.cause_pending(RedrawCause::Expose));
    assert!(!redraw.cause_pending(RedrawCause::Chrome));
    assert!(!redraw.cause_pending(RedrawCause::Output));
    let TakeOutcome::Trace(trace) = app.take_echo_watch(pane_id, token) else {
        panic!("armed watch must transfer");
    };
    assert!(trace.appearance.is_none());
    let EchoTimelineTakeV1::Timeline(timeline) = app.take_echo_timeline_v1(pane_id, token) else {
        panic!("armed timeline must transfer");
    };
    assert_eq!(timeline.flood_services.len(), 1);
    assert!(timeline.events.iter().any(|event| matches!(
        event.kind,
        EchoTimelineKindV1::OutputCheck { generation: 0, outcome: OutputCheckOutcomeV1::None, .. }
    )));
}

/// A ready idle view is consumed after the swap even if a fresh notification takes the token
/// immediately. Servicing that queued notification must not return a second build credit.
#[test]
fn adoption_cannot_clear_a_fresh_token_acquired_after_acknowledgement() {
    let (mut app, main, _) = owners();
    let pane_id = tab_pane(&app, main, 0);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    *pane.redraw_target.lock() = Some(main);
    let seed = pane.display_view().unwrap().serial;
    pane.display_changed();
    pane.request_view(pane.display_key());
    assert!(pane.service_local_view());
    let producer = pane.view_producer.try_recv().unwrap();
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(pane);
    let wakeups = producer.wakeups().clone();
    assert_eq!(worker_flush(&app, main, pane_id), [main]);
    super::pause_after_acknowledge(move || {
        assert!(wakeups.is_empty(), "no credit before acknowledgement");
        let mut queued = None;
        handles.send_output_with(|owner| {
            queued = Some(owner);
            true
        });
        assert_eq!(queued, Some(main));
    });
    service(&mut app, main, pane_id);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(pane.output_outstanding.load(Ordering::Acquire));
    assert_eq!(pane.display_view().unwrap().serial, seed + 1);
    producer.wakeups().try_recv().unwrap();
    let causes = app.registry.windows[&main].redraw.snapshot();
    service(&mut app, main, pane_id);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    assert!(producer.wakeups().is_empty());
    assert_eq!(app.registry.windows[&main].redraw.snapshot(), causes);
    pane.return_producer.try_send(producer).unwrap();
}

/// An output wake is not permission to display a synchronized prefix or spend a reset.
/// A long tagged deadline keeps the real hold in force until the explicit reset.
#[test]
fn synchronized_hold_keeps_ready_credit_until_reset() {
    let (mut app, main, _) = owners();
    let pane_id = tab_pane(&app, main, 0);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let seed = pane.display_view().unwrap().clone();
    pane.display_changed();
    pane.request_view(pane.display_key());
    assert!(pane.service_local_view());
    let producer = pane.view_producer.try_recv().unwrap();
    assert_eq!(app.__test_publish_pane_output(main, pane_id, b"\x1b[?2026hpartial"), [main]);
    let pane = app.registry.pane(pane_id).unwrap();
    let epoch = pane.parser.lock().synchronized_output().epoch;
    pane.sync_deadline_word.store(
        crate::app::spawn_pane::pack_sync_deadline(epoch, Instant::now() + Duration::from_secs(60)),
        Ordering::Relaxed,
    );
    service(&mut app, main, pane_id);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(Arc::ptr_eq(&seed, pane.display_view().unwrap()));
    assert!(pane.publication.has_ready());
    assert!(producer.wakeups().is_empty());
    assert_eq!(app.__test_publish_pane_output(main, pane_id, b"\x1b[?2026l"), [main]);
    service(&mut app, main, pane_id);
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!(pane.display_view().unwrap().serial, seed.serial + 1);
    assert_eq!(pane.display_view().unwrap().output_generation, 0);
    assert_eq!(pane.presented_sync_resets, 0);
    assert_eq!(pane.observed_output_generation, 0);
    assert_eq!(producer.wakeups().len(), 1);
    pane.return_producer.try_send(producer).unwrap();
}

/// A worker flush that lands at the pause point between the acknowledgement and the visible-output
/// check finds the token clear and sends a fresh event, and servicing it shows the latest output.
/// Were the acknowledgement after the check, that flush would coalesce into the serviced event.
#[test]
fn a_flush_between_acknowledgement_and_check_sends_a_fresh_event() {
    use std::cell::RefCell;
    let (mut app, _, child) = owners();
    let pane = tab_pane(&app, child, 0);
    *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
    worker_batch(&app, child, pane, b"first");
    assert_eq!(worker_flush(&app, child, pane), [child]);
    let state = &app.registry.windows[&child].panes[&pane];
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(state);
    let (target, outstanding) = (state.redraw_target.clone(), state.output_outstanding.clone());
    let queued = std::rc::Rc::new(RefCell::new(Vec::new()));
    let hook_queued = std::rc::Rc::clone(&queued);
    super::pause_after_acknowledge(move || {
        crate::app::spawn_pane::process_pane_vt_batch_and_publish(
            &handles,
            b"second",
            None,
            &mut None,
            &mut crate::app::spawn_pane::SyncLatch::default(),
            None,
            |_| {},
        );
        crate::app::spawn_pane::send_output_redraw(
            &target,
            &outstanding,
            None,
            Instant::now,
            |window| {
                hook_queued.borrow_mut().push(window);
                true
            },
        );
    });
    let event = OutputEvent::Pane { window_id: child, pane_id: pane };

    app.service_output_event(event, Instant::now());

    assert_eq!(*queued.borrow(), [child], "the flush after the acknowledgement sends");
    assert!(app.registry.windows[&child].redraw.request_in_flight);
    present(&mut app, child);
    app.service_output_event(event, Instant::now());
    present(&mut app, child);
    let state = &app.registry.windows[&child].panes[&pane];
    assert_eq!(state.output_generation.load(Ordering::Acquire), 2);
    assert_eq!(state.observed_output_generation, 2, "the latest output is shown");
    assert!(!state.output_outstanding.load(Ordering::Acquire));
}

/// An output event queued before its pane's tab moves to another window is acknowledged on the
/// pane and requests a frame from the window that owns the pane now, never from the old owner.
#[test]
fn output_event_queued_before_a_transfer_requests_only_the_new_owner() {
    let (mut app, main, child) = owners();
    let pane = tab_pane(&app, main, 0);
    *app.registry.windows[&main].panes[&pane].redraw_target.lock() = Some(main);
    worker_batch(&app, main, pane, b"moved");
    assert_eq!(worker_flush(&app, main, pane), [main]);
    // A headless destination needs explicit geometry to accept a tab.
    app.registry.windows.get_mut(&child).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 500.0), 10.0, 20.0));
    app.transfer_tab(None, 0, Some(child), 2).unwrap();
    let main_causes = app.registry.windows[&main].redraw.snapshot();
    let main_output = app.registry.windows[&main].redraw.cause_generation(RedrawCause::Output);
    let child_output = app.registry.windows[&child].redraw.cause_generation(RedrawCause::Output);
    app.registry.windows.get_mut(&child).unwrap().redraw.request_in_flight = false;

    app.service_output_event(OutputEvent::Pane { window_id: main, pane_id: pane }, Instant::now());

    assert!(!app.registry.windows[&child].panes[&pane].output_outstanding.load(Ordering::Acquire));
    assert_eq!(
        app.registry.windows[&main].redraw.snapshot(),
        main_causes,
        "the old owner is untouched"
    );
    assert_eq!(
        app.registry.windows[&main].redraw.cause_generation(RedrawCause::Output),
        main_output
    );
    assert!(
        app.registry.windows[&child].redraw.cause_generation(RedrawCause::Output) > child_output
    );
    assert!(app.registry.windows[&child].redraw.request_in_flight);
}

/// A late output event for a pane retired after its worker cloned the redraw target finds no pane
/// and does nothing: no frame request and no cause in any window.
#[test]
fn late_output_event_for_a_retired_pane_does_nothing() {
    let (mut app, main, child) = owners();
    let pane = tab_pane(&app, child, 0);
    *app.registry.windows[&child].panes[&pane].redraw_target.lock() = Some(child);
    worker_batch(&app, child, pane, b"last words");
    let cloned_target = *app.registry.windows[&child].panes[&pane].redraw_target.lock();
    let retired = app.registry.windows.get_mut(&child).unwrap().panes.detach(pane).unwrap();
    app.retire_pane(retired);
    let causes = [main, child].map(|id| app.registry.windows[&id].redraw.snapshot());
    let before = native_requests();

    app.service_output_event(
        OutputEvent::Pane { window_id: cloned_target.unwrap(), pane_id: pane },
        Instant::now(),
    );

    assert_eq!(native_requests(), before);
    assert_eq!([main, child].map(|id| app.registry.windows[&id].redraw.snapshot()), causes);
    assert!(!app.registry.windows[&child].redraw.request_in_flight);
}

/// Whether the variant use at `offset` in `code` is a match pattern: after its fields, `=>` or
/// `|` follows.
fn is_pattern(code: &str, offset: usize) -> bool {
    let rest = &code[offset..];
    let after_name = rest
        .find(|character: char| {
            !(character.is_alphanumeric() || character == '_' || character == ':')
        })
        .unwrap_or(rest.len());
    let mut tail = rest[after_name..].trim_start();
    if let Some(open) =
        tail.chars().next().filter(|character| *character == '{' || *character == '(')
    {
        let close = if open == '{' { '}' } else { ')' };
        let mut depth = 0usize;
        for (index, character) in tail.char_indices() {
            if character == open {
                depth += 1;
            } else if character == close {
                depth -= 1;
                if depth == 0 {
                    tail = tail[index + 1..].trim_start();
                    break;
                }
            }
        }
    }
    tail.starts_with("=>") || tail.starts_with('|')
}

/// Each output-event variant `text` builds (not matches), once per construction, in code only.
fn output_event_builders(text: &str) -> Vec<&'static str> {
    let (_, code) = crate::app::source_scan_support::code_views(text);
    let mut builders = Vec::new();
    for variant in ["UserEvent::PaneOutput", "UserEvent::RequestRedraw"] {
        for (offset, _) in code.match_indices(variant) {
            if !is_pattern(&code, offset) {
                builders.push(variant);
            }
        }
    }
    builders
}

/// Sources whose real code builds one `RequestRedraw` after a literal or comment that a naive
/// scan misreads, and sources whose only mention is inside a comment or literal.
const BUILDER_FIXTURES: [(&str, &str, usize); 7] = [
    (
        "escaped quote char literal",
        "fn case() {\n    let quote = '\\\"';\n    send(UserEvent::RequestRedraw(window));\n}\n",
        1,
    ),
    (
        "raw string with a quote inside",
        "fn case() {\n    let text = r#\"say \"hi\"\"#;\n    send(UserEvent::RequestRedraw(window));\n}\n",
        1,
    ),
    (
        "nested block comment",
        "fn case() {\n    /* outer /* inner */ UserEvent::RequestRedraw(window) */\n}\n",
        0,
    ),
    (
        "send inside a raw string",
        "fn case() {\n    let text = r#\"UserEvent::RequestRedraw(window)\"#;\n}\n",
        0,
    ),
    (
        "send inside a line comment",
        "fn case() {\n    // send(UserEvent::RequestRedraw(window));\n}\n",
        0,
    ),
    (
        "CRLF line endings",
        "fn case() {\r\n    // a comment\r\n    send(UserEvent::RequestRedraw(window));\r\n}\r\n",
        1,
    ),
    (
        "match pattern only",
        "fn case(event: UserEvent) {\n    match event {\n        UserEvent::PaneOutput { pane_id, .. } => drop(pane_id),\n        _ => {}\n    }\n}\n",
        0,
    ),
];

/// The builder scan finds every real construction and none hidden in comments or literals,
/// whatever literal or comment precedes it and whatever the line endings.
#[test]
fn builder_scan_sees_only_real_constructions() {
    let mut wrong = Vec::new();
    for (name, source, expected) in BUILDER_FIXTURES {
        let found = output_event_builders(source).len();
        if found != expected {
            wrong.push(format!("{name}: found {found}, expected {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Dispatch with the App clock rather than an externally supplied event timestamp.
fn service_native_output(app: &mut App, event: OutputEvent) {
    app.service_output_event(event, None);
}

/// A retired pane needs no timestamp. A live event must sample exactly once between
/// releasing its token and a worker rearming it, not at entry or after the rearm.
#[test]
fn native_output_clock_samples_once_between_ack_and_rearm() {
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;

    struct Probe {
        token: Arc<AtomicBool>,
        samples: Vec<bool>,
    }
    thread_local! {
        static CLOCK: RefCell<Option<Probe>> = const { RefCell::new(None) };
    }
    struct Restore(Option<Probe>, Option<Box<dyn FnOnce()>>);
    // Lifecycle: neither the clock nor an unconsumed rearm may leak into another test.
    impl Drop for Restore {
        fn drop(&mut self) {
            CLOCK.set(self.0.take());
            AFTER_ACKNOWLEDGE.set(self.1.take());
        }
    }

    let (mut app, main, child) = owners();
    let retired = tab_pane(&app, child, 1);
    let detached = app.registry.windows.get_mut(&child).unwrap().panes.detach(retired).unwrap();
    app.retire_pane(detached);
    let pane_id = tab_pane(&app, child, 0);
    let pane = &app.registry.windows[&child].panes[&pane_id];
    *pane.redraw_target.lock() = Some(child);
    let token = Arc::clone(&pane.output_outstanding);
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(pane);
    let probe = Probe { token: Arc::clone(&token), samples: Vec::new() };
    let _restore = Restore(CLOCK.replace(Some(probe)), AFTER_ACKNOWLEDGE.take());
    app.__test_set_dispatch_clock(|| {
        CLOCK.with_borrow_mut(|probe| {
            let probe = probe.as_mut().unwrap();
            probe.samples.push(probe.token.load(Ordering::Acquire));
        });
        Instant::now()
    });
    let samples =
        || CLOCK.with_borrow_mut(|probe| std::mem::take(&mut probe.as_mut().unwrap().samples));
    service_native_output(&mut app, OutputEvent::Explicit(main));
    let explicit = samples();
    service_native_output(&mut app, OutputEvent::Pane { window_id: child, pane_id: retired });
    let stale = samples();

    assert_eq!(worker_flush(&app, child, pane_id), [child]);
    assert!(token.load(Ordering::Acquire));
    super::pause_after_acknowledge(move || {
        handles.send_output_with(|target| {
            assert_eq!(target, child);
            true
        });
    });
    service_native_output(&mut app, OutputEvent::Pane { window_id: child, pane_id });
    let live = samples();
    assert!(token.load(Ordering::Acquire), "the fresh token survives service");
    assert_eq!((explicit, stale, live), (vec![false], vec![], vec![false]));
}

/// Both native arms must leave sampling to the service; an event-entry timestamp
/// can predate a quiet timeout that coalesces into the outstanding pane wake.
#[test]
fn native_output_arms_delegate_clock_sampling_to_the_service() {
    let (_, code) = crate::app::source_scan_support::code_views(include_str!("event_loop.rs"));
    let compact = code.split_whitespace().collect::<String>();
    for (pattern, event) in [
        ("RequestRedraw(window_id)", "Explicit(window_id)"),
        ("PaneOutput{window_id,pane_id}", "Pane{window_id,pane_id}"),
    ] {
        let arm = format!(
            "UserEvent::{pattern}=>{{self.service_output_event(OutputEvent::{event},None);}}"
        );
        assert!(compact.contains(&arm), "native arm must defer its clock: {pattern}");
    }
}

/// Both output arms of `do_user_event` call only `service_output_event`. In the app sources a
/// `PaneOutput` is built by the VT worker, and once by the adoption of the early pane, whose worker
/// had no window to wake before; no `RequestRedraw` is built.
#[test]
fn output_arms_route_only_through_the_service_and_only_the_worker_builds_pane_output() {
    let (_, event_loop) = crate::app::source_scan_support::code_views(concat!(
        include_str!("event_loop.rs"),
        "\n",
        include_str!("event_loop_wait.rs")
    ));
    for variant in ["UserEvent::RequestRedraw", "UserEvent::PaneOutput"] {
        let start = event_loop.find(variant).unwrap_or_else(|| panic!("{variant} arm"));
        let arrow = start + event_loop[start..].find("=>").unwrap() + 2;
        let body = event_loop[arrow..].trim_start();
        let end = if body.starts_with('{') {
            let mut depth = 0usize;
            body.char_indices()
                .find(|(_, character)| {
                    match character {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })
                .map_or(body.len(), |(index, _)| index + 1)
        } else {
            body.find(',').unwrap_or(body.len())
        };
        let body = &body[..end];
        assert_eq!(body.matches("self.").count(), 1, "{variant} arm: {body}");
        assert!(body.contains("self.service_output_event("), "{variant} arm: {body}");
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![root.clone()];
    let mut builders = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") {
                continue;
            }
            for variant in output_event_builders(&std::fs::read_to_string(&path).unwrap()) {
                builders.push(format!("{name}: {variant}"));
            }
        }
    }
    builders.sort();
    assert_eq!(
        builders,
        ["prestart.rs: UserEvent::PaneOutput", "spawn_pane_output.rs: UserEvent::PaneOutput"]
    );
    // The early pane's one event belongs to its adoption, after the target names a window.
    let early = include_str!("prestart.rs");
    let adoption = early.find("fn adopt_prestarted(").unwrap();
    let target =
        adoption + early[adoption..].find("redraw_target.lock() = Some(window_id)").unwrap();
    let retirement = early.find("fn retire_prestarted(").unwrap();
    assert!((target..retirement).contains(&early.find("UserEvent::PaneOutput").unwrap()));
}

/// `owners()` with the alerts segment listed on the child window's strip.
fn alerting_owners() -> (App, WindowId, WindowId) {
    let (mut app, main, child) = owners();
    app.registry.windows.get_mut(&child).unwrap().alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings::default());
    (app, main, child)
}

/// Service the pane's output event as the event loop would.
fn service(app: &mut App, child: WindowId, pane_id: u64) {
    app.service_output_event(OutputEvent::Pane { window_id: child, pane_id }, Instant::now());
}

/// A bell in a hidden tab marks it once; a bell in the active tab marks nothing, and leaving that
/// tab acknowledges it, so the ring the user saw is never replayed. Visiting clears the mark.
#[test]
fn bell_marks_a_hidden_tab_until_it_is_visited() {
    let (mut app, _main, child) = alerting_owners();
    let (active, hidden) = (tab_pane(&app, child, 0), tab_pane(&app, child, 1));
    worker_batch(&app, child, hidden, b"\x07\x07\x07");
    assert_eq!(
        app.registry.windows[&child].panes[&hidden].bells.load(Ordering::Relaxed),
        1,
        "one per batch"
    );
    service(&mut app, child, hidden);
    assert!(app.registry.windows[&child].tabs.tabs()[1].marks.bell);
    assert_eq!(
        app.registry.windows[&child].panes[&hidden].acked_bells, 0,
        "service never acknowledges"
    );

    worker_batch(&app, child, active, b"\x07");
    service(&mut app, child, active);
    assert!(
        !app.registry.windows[&child].tabs.tabs()[0].marks.is_marked(),
        "the active tab is never marked"
    );
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "visited");
    service(&mut app, child, active);
    assert!(!app.registry.windows[&child].tabs.tabs()[0].marks.is_marked(), "a ring the user saw");
}

/// Without alerts listed nothing is marked; an OSC 9 notification marks nothing until the
/// notification parser lands, and its OSC-terminating BEL is not a bell, nor is a ConEmu `9;4`.
#[test]
fn osc_9_and_unlisted_alerts_mark_nothing() {
    let (mut app, _main, child) = owners();
    let hidden = tab_pane(&app, child, 1);
    worker_batch(&app, child, hidden, b"\x07");
    service(&mut app, child, hidden);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "alerts not listed");

    let (mut app, _main, child) = alerting_owners();
    let hidden = tab_pane(&app, child, 1);
    for sequence in [&b"\x1b]9;4;1;50\x07"[..], b"\x1b]9;1;100\x07", b"\x1b]9;build done\x07"] {
        worker_batch(&app, child, hidden, sequence);
        service(&mut app, child, hidden);
    }
    assert_eq!(app.registry.windows[&child].panes[&hidden].bells.load(Ordering::Relaxed), 0);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked());
}

/// A command that ran at least `min_secs` and ended in a hidden tab marks it with its duration; a
/// shorter one marks nothing, and a command end queued before a visit is drained as seen.
#[test]
fn finished_command_marks_a_hidden_tab_after_min_secs() {
    use sonicterm_vt::vt::CommandEvent;
    let (mut app, _main, child) = alerting_owners();
    let hidden = tab_pane(&app, child, 1);
    let push = |app: &App, secs| {
        app.registry.windows[&child].panes[&hidden].command_events.lock().push(PaneCommandEvent {
            event: CommandEvent::CmdEnd(Some(0)),
            at: Instant::now(),
            duration: Some(Duration::from_secs(secs)),
        });
    };
    push(&app, 5);
    app.command_maintenance(child, Instant::now());
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(), "under min_secs");
    push(&app, 12);
    app.command_maintenance(child, Instant::now());
    assert_eq!(app.registry.windows[&child].tabs.tabs()[1].marks.finished_secs, Some(12));
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    push(&app, 30);
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
    app.acknowledge_tab_activations();
    app.command_maintenance(child, Instant::now());
    assert!(
        !app.registry.windows[&child].tabs.tabs()[1].marks.is_marked(),
        "seen during the visit"
    );
}

/// The alerts click activates the next marked tab after the active one.
#[test]
fn alerts_click_goes_to_the_next_marked_tab() {
    let (mut app, _main, child) = alerting_owners();
    app.registry.windows.get_mut(&child).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.activate_next_alert(child);
    assert_eq!(app.registry.windows[&child].tabs.active_index(), 1);
    assert!(!app.registry.windows[&child].tabs.tabs()[1].marks.is_marked());
}
