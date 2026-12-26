//! Pins the server's life inside the App: off by default, a reload that changes nothing keeps
//! the generation, a control change or disable revokes queued work, the loop answers resolved
//! panes with their handles, and stale, late or orphaned requests are dropped unrun.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::Keymap;
use sonicterm_cfg::theme::Theme;
use sonicterm_vt::vt::CaptureStagingPool;

use super::*;
use crate::app::media::InlineMediaPool;
use crate::app::window_state::window_redraw_requests;

/// An App on private pools, as unit tests build one.
pub(super) fn test_app() -> App {
    App::new(Theme::default(), Config::default(), Keymap::default())
        .with_capture_staging_pool(CaptureStagingPool::new())
        .with_inline_media_pool(InlineMediaPool::new())
}

/// A visible workerless pane with a bounded headless sink for release and inbox notices.
fn local_view_fixture(
    capacity: usize,
) -> (App, u64, Arc<McpShared>, std::sync::mpsc::Receiver<crate::app::UserEvent>) {
    let mut app = test_app();
    let pane_id = app.__test_seed_tab("held");
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let (send, events) = sync_channel(capacity);
    shared.events.set(send).unwrap();
    (app, pane_id, shared, events)
}

// A connection holding the parser is the only concurrent writer of the release notification.
// Hold its actual bounded guard across the UI miss and return without another output byte.
#[test]
fn local_view_wakes_after_the_last_mcp_reader_releases() {
    let (mut app, pane_id, _, events) = local_view_fixture(2);
    let entry = app.mcp_resolve_pane(pane_id).unwrap();
    let before = entry.change_signal.sequence();
    let (entered, locked) = sync_channel(1);
    let (release, proceed) = sync_channel(1);
    let reader = entry.clone();
    let task = std::thread::spawn(move || {
        let _guard = reader.try_parser_for(super::super::read::PARSER_WAIT).unwrap();
        entered.send(()).unwrap();
        proceed.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    locked.recv_timeout(Duration::from_secs(5)).unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let key = request_local_view(pane);
    assert!(!pane.service_local_view());
    assert!(!pane.service_local_view());
    assert!(events.try_recv().is_err());
    release.send(()).unwrap();
    task.join().unwrap();
    assert!(entry.try_parser().is_some());
    assert_eq!(before, entry.change_signal.sequence());
    assert_eq!(entry.output_generation.load(Ordering::Acquire), 0);
    let event = events.try_recv().expect("local capture needs one release-driven wake");
    assert!(events.try_recv().is_err());
    let ticket = local_ticket(event, pane_id);
    app.handle_local_view_released(pane_id, ticket);
    let pane = app.registry.pane_mut(pane_id).unwrap();
    // A release must install the replacement before requesting the redraw, not just queue it.
    let view = pane.display_view().unwrap();
    assert_eq!(view.key(), key);
    assert_eq!(view.output_generation, 0);
    assert!(!pane.publication.has_ready());
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    assert_eq!(entry.change_signal.sequence(), before);
    // A drained ready slot alone cannot distinguish replay from a second immediate adoption.
    let serial = view.serial;
    let owner = app.registry.window_of_pane(pane_id).unwrap();
    assert!(app.registry.windows[&owner].redraw.request_in_flight);
    let causes = app.registry.windows[&owner].redraw.snapshot();
    let requests = window_redraw_requests();
    app.handle_local_view_released(pane_id, ticket);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(!pane.publication.has_ready());
    assert_eq!(pane.display_view().unwrap().serial, serial);
    assert_eq!(app.registry.windows[&owner].redraw.snapshot(), causes);
    assert_eq!(window_redraw_requests(), requests);
}

fn request_local_view(pane: &mut crate::app::PaneState) -> crate::app::pane_publication::ViewKey {
    // An owner can already hold a seed. Force a fresh demand without simulating PTY output.
    pane.display_changed();
    let key = pane.display_key();
    pane.request_view(key);
    key
}

fn local_ticket(event: crate::app::UserEvent, expected: u64) -> u64 {
    let crate::app::UserEvent::LocalViewReleased { pane_id, ticket } = event else {
        panic!("a display retry must not synthesize output or MCP work");
    };
    assert_eq!(pane_id, expected);
    ticket
}

// A new reader can own the parser by the time the UI consumes a release. Clear the queued
// token before retrying so that reader's eventual release can post one more event.
#[test]
fn local_view_rearms_if_a_second_reader_wins_the_retry() {
    let (mut app, pane_id, _, events) = local_view_fixture(3);
    let entry = app.mcp_pane_entries().pop().unwrap();
    let owner = app.registry.window_of_pane(pane_id).unwrap();
    let causes = app.registry.windows[&owner].redraw.snapshot();
    let requests = window_redraw_requests();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let old = Arc::clone(pane.display_view().unwrap());
    let key = request_local_view(pane);
    let guard = entry.try_parser().unwrap();
    assert!(!pane.service_local_view());
    drop(guard);
    let first = local_ticket(events.try_recv().unwrap(), pane_id);
    let second = entry.try_parser().unwrap();
    app.handle_local_view_released(pane_id, first);
    assert!(!app.registry.pane(pane_id).unwrap().publication.has_ready());
    drop(second);
    let next = local_ticket(events.try_recv().unwrap(), pane_id);
    assert_ne!(first, next);
    // The parser is free now, so accepting the stale ticket would visibly replace the old Arc.
    app.handle_local_view_released(pane_id, first);
    let pane = app.registry.pane(pane_id).unwrap();
    assert!(!pane.publication.has_ready());
    assert!(Arc::ptr_eq(&old, pane.display_view().unwrap()));
    assert_eq!(app.registry.windows[&owner].redraw.snapshot(), causes);
    assert_eq!(window_redraw_requests(), requests);
    app.handle_local_view_released(pane_id, next);
    let fresh = app.registry.pane(pane_id).unwrap().display_view().unwrap();
    assert_eq!(fresh.key(), key);
    assert!(fresh.serial > old.serial);
    assert_eq!(window_redraw_requests(), requests + 1);
    drop(entry.try_parser().unwrap());
    assert!(events.try_recv().is_err());
}

// An old entry may outlive its owner. Its release cannot wake a hidden pane, consume the new
// pane's ticket, or deliver work after retirement. Each replacement has its own signal.
#[test]
fn local_view_release_respects_hide_close_and_reused_pane_ids() {
    let (mut app, pane_id, _, events) = local_view_fixture(3);
    let old = app.mcp_resolve_pane(pane_id).unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let key = request_local_view(pane);
    let held = old.try_parser().unwrap();
    assert!(!pane.service_local_view());
    pane.deactivate_view();
    drop(held);
    assert!(events.try_recv().is_err(), "hidden demand must be cancelled");
    pane.request_view(key);
    let held = old.try_parser().unwrap();
    assert!(!pane.service_local_view());
    drop(held);
    let stale = local_ticket(events.try_recv().unwrap(), pane_id);
    let replacement = crate::app::PaneState::new_with_media_pool(
        crate::app::mcp::test_entry(80, 24, 100).parser,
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
    retired.close_view();
    let current = app.mcp_resolve_pane(pane_id).unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    // The numeric id survived replacement, not its display authority.
    pane.activate_display();
    let replacement_key = request_local_view(pane);
    assert_ne!(key.owner_epoch, replacement_key.owner_epoch);
    let held = current.try_parser().unwrap();
    assert!(!pane.service_local_view());
    drop(held);
    let fresh = local_ticket(events.try_recv().unwrap(), pane_id);
    assert_ne!(stale, fresh);
    app.handle_local_view_released(pane_id, stale);
    assert!(!app.registry.pane(pane_id).unwrap().publication.has_ready());
    assert!(!app.registry.windows[&owner].redraw.request_in_flight);
    app.handle_local_view_released(pane_id, fresh);
    assert_eq!(app.registry.pane(pane_id).unwrap().display_view().unwrap().key(), replacement_key);
    drop(old.try_parser().unwrap());
    assert!(events.try_recv().is_err());
}

// A missing native proxy is not an accepted display notification. A later read through the
// real read helper must still be able to post, even for a server already removed from the App.
#[test]
fn local_view_refused_send_does_not_strand_the_release_ticket() {
    let mut app = test_app();
    let pane_id = app.__test_seed_tab("held");
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let entry = app.mcp_resolve_pane(pane_id).unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let key = request_local_view(pane);
    let guard = entry.try_parser().unwrap();
    assert!(!pane.service_local_view());
    drop(guard);
    let (send, events) = sync_channel(1);
    shared.events.set(send).unwrap();
    app.services.mcp_server = None;
    let read = super::super::read::read_pane(
        &entry,
        super::super::read::ReadMode::Screen,
        super::super::read::ReadLimits::clamped(None, None),
    );
    assert!(!read.busy);
    let ticket =
        local_ticket(events.try_recv().expect("refused retry must not stay queued"), pane_id);
    app.handle_local_view_released(pane_id, ticket);
    assert_eq!(app.registry.pane(pane_id).unwrap().display_view().unwrap().key(), key);
}

// The synchronous sink probes the underlying mutex during submission, not after the guard's
// destructor returns. Failed immediate and bounded attempts do not own anything to release.
#[test]
fn local_view_unlock_precedes_send_and_failed_probes_never_post() {
    let (mut app, pane_id, shared, events) = local_view_fixture(2);
    let entry = app.mcp_resolve_pane(pane_id).unwrap();
    assert!(shared.probe_on_send.set(Arc::clone(&entry.parser)).is_ok());
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let key = request_local_view(pane);
    let reader = entry.try_parser_for(super::super::read::PARSER_WAIT).unwrap();
    assert!(!pane.service_local_view());
    assert!(entry.try_parser().is_none());
    assert!(entry.try_parser_for(Duration::ZERO).is_none());
    assert!(events.try_recv().is_err());
    drop(reader);
    let ticket = local_ticket(events.try_recv().unwrap(), pane_id);
    assert!(events.try_recv().is_err());
    app.handle_local_view_released(pane_id, ticket);
    assert_eq!(app.registry.pane(pane_id).unwrap().display_view().unwrap().key(), key);
}

// A registered MCP waiter is parked before the local miss. Only a real change notification
// may advance its sequence or finish the wait; the release event is for the UI alone.
#[test]
fn local_view_release_leaves_a_parked_mcp_waiter_asleep() {
    let (mut app, pane_id, shared, events) = local_view_fixture(2);
    let entry = app.mcp_resolve_pane(pane_id).unwrap();
    let signal = &entry.change_signal;
    let seen = signal.sequence();
    let (parking, parked) = std::sync::mpsc::channel();
    *signal.park_notifier.lock() = Some(parking);
    let (finished, result) = sync_channel(1);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _registered = shared.register_waiter(signal);
            let observed = signal.wait_past(seen, Instant::now() + Duration::from_secs(10));
            finished.send(observed).unwrap();
        });
        parked.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(signal.sequence(), seen); // The waiter released the state mutex into wait_past.
        assert_eq!(shared.waiter_count(), 1);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let key = request_local_view(pane);
        let reader = entry.try_parser().unwrap();
        assert!(!pane.service_local_view());
        drop(reader);
        let ticket = local_ticket(events.try_recv().unwrap(), pane_id);
        app.handle_local_view_released(pane_id, ticket);
        assert_eq!(app.registry.pane(pane_id).unwrap().display_view().unwrap().key(), key);
        assert_eq!(signal.sequence(), seen);
        assert!(matches!(result.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        assert_eq!(shared.waiter_count(), 1);
        signal.notify();
        assert_eq!(result.recv_timeout(Duration::from_secs(5)).unwrap(), seen + 1);
    });
    assert_eq!(shared.waiter_count(), 0);
    assert!(events.try_recv().is_err());
}

// Each kind of wake coalesces only with its own kind. Exercise the actual list request and
// about-to-wait rearm, including a release that precedes the MCP wake rather than following it.
#[test]
fn local_view_release_and_mcp_request_keep_independent_credits_in_either_order() {
    use super::super::dispatch::wake_pending;
    use crate::app::UserEvent;
    for release_first in [false, true] {
        let (mut app, pane_id, shared, events) = local_view_fixture(4);
        let entry = app.mcp_resolve_pane(pane_id).unwrap();
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let key = request_local_view(pane);
        let reader = entry.try_parser().unwrap();
        assert!(!pane.service_local_view());
        let (queued, answer) = request(
            shared.generation.load(Ordering::Acquire),
            Instant::now() + Duration::from_secs(5),
            false,
        );
        let queue_request = || {
            shared.inbox.lock().push(queued);
            assert!(shared.wake());
            assert!(shared.wake());
        };
        if release_first {
            drop(reader);
            assert!(!wake_pending(&shared));
            queue_request();
        } else {
            queue_request();
            drop(reader);
        }
        drop(entry.try_parser().unwrap());
        assert!(wake_pending(&shared));
        for local in [release_first, !release_first] {
            let event = events.try_recv().unwrap();
            if local {
                let pending = wake_pending(&shared);
                app.handle_local_view_released(pane_id, local_ticket(event, pane_id));
                assert_eq!(wake_pending(&shared), pending);
                assert_eq!(app.registry.pane(pane_id).unwrap().display_view().unwrap().key(), key);
            } else {
                assert_eq!(event, UserEvent::McpRequest);
                app.drain_mcp_requests();
                assert!(matches!(answer.try_recv(), Ok(LoopReply::Panes(_, None))));
                assert!(wake_pending(&shared));
                shared.wake_for_backlog();
                assert!(!wake_pending(&shared));
            }
        }
        assert!(events.try_recv().is_err());
        assert_eq!(entry.output_generation.load(Ordering::Acquire), 0);
    }
}

// Delivery after revocation is inert whether the pane is still present but hidden or already
// retired. A queued ticket cannot create demand or consume an output event.
#[test]
fn local_view_queued_before_hide_or_retirement_cannot_redraw() {
    for retire in [false, true] {
        let (mut app, pane_id, _, events) = local_view_fixture(2);
        let owner = app.registry.window_of_pane(pane_id).unwrap();
        let entry = app.mcp_resolve_pane(pane_id).unwrap();
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let key = request_local_view(pane);
        let reader = entry.try_parser().unwrap();
        assert!(!pane.service_local_view());
        drop(reader);
        let ticket = local_ticket(events.try_recv().unwrap(), pane_id);
        if retire {
            pane.close_view();
            let detached =
                app.registry.windows.get_mut(&owner).unwrap().panes.detach(pane_id).unwrap();
            app.retire_pane(detached);
            assert!(app.registry.pane(pane_id).is_none());
        } else {
            app.hide_main_window();
        }
        let before = app.registry.windows[&owner].redraw.snapshot();
        let requests = window_redraw_requests();
        app.handle_local_view_released(pane_id, ticket);
        assert_eq!(app.registry.windows[&owner].redraw.snapshot(), before);
        assert_eq!(window_redraw_requests(), requests);
        if !retire {
            let pane = app.registry.pane_mut(pane_id).unwrap();
            assert!(pane.display_view().is_none() && !pane.publication.has_ready());
            assert!(pane.take_ready_view(key).is_none());
            // Hidden content must wait for a real show, not a late release or UI attempt.
            pane.parser.lock().advance(b"\x1b]2;while hidden\x07");
            assert!(!pane.adopt_display_view());
            assert!(pane.display_view().is_none() && !pane.publication.has_ready());
            app.show_main_window();
            let shown = app.registry.pane(pane_id).unwrap().display_view().unwrap();
            assert_eq!(shown.payload.facts.title(), Some("while hidden"));
        }
        assert!(events.try_recv().is_err());
    }
}

// The same pane can move to another window or back to its original one while a notice is queued.
// The notice only invites a probe: the current request, grid and owner decide what gets published.
#[test]
fn local_view_coalesced_notice_after_reparent_or_aba_retries_only_fresh_demand() {
    use crate::app::redraw::RedrawCause;
    for round_trip in [false, true] {
        let mut app = test_app();
        let pane_id = app.__test_seed_tab("held");
        let main = app.registry.main_window_id.unwrap();
        let child = app.__test_seed_child_window(&["other"]);
        for window in [main, child] {
            app.registry.windows.get_mut(&window).unwrap().test_pane_viewport =
                Some((sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 500.0), 10.0, 20.0));
        }
        let shared = install_server(&mut app, enabled(McpControl::Agent));
        let (send, events) = sync_channel(3);
        shared.events.set(send).unwrap();
        let entry = app.mcp_resolve_pane(pane_id).unwrap();
        let pane = app.registry.pane_mut(pane_id).unwrap();
        pane.parser.lock().advance(b"\x1b]2;prior\x07");
        let prior = request_local_view(pane);
        let reader = entry.try_parser().unwrap();
        assert!(!pane.service_local_view());
        drop(reader);
        pane.deactivate_view();
        app.transfer_tab(None, 0, Some(child), 1).unwrap();
        if round_trip {
            app.transfer_tab(Some(child), 1, None, 0).unwrap();
        }
        let (owner, other) = if round_trip { (main, child) } else { (child, main) };
        assert_eq!(app.registry.window_of_pane(pane_id), Some(owner));
        let pane = app.registry.pane_mut(pane_id).unwrap();
        pane.parser.lock().advance(b"\x1b]2;current\x07");
        let current = request_local_view(pane);
        assert_ne!(current.owner_epoch, prior.owner_epoch);
        let reader = entry.try_parser().unwrap();
        assert!(!pane.service_local_view());
        drop(reader);
        let ticket = local_ticket(events.try_recv().unwrap(), pane_id);
        assert!(events.try_recv().is_err(), "one queued notice spans both releases");
        let token = Arc::clone(&pane.output_outstanding);
        token.store(true, Ordering::Release);
        let before_other = app.registry.windows[&other].redraw.snapshot();
        let redraw = &mut app.registry.windows.get_mut(&owner).unwrap().redraw;
        redraw.request_in_flight = false;
        let output = redraw.cause_generation(RedrawCause::Output);
        let expose = redraw.cause_generation(RedrawCause::Expose);
        let requests = window_redraw_requests();
        app.handle_local_view_released(pane_id, ticket);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        assert!(pane.take_ready_view(prior).is_none());
        let published = pane.display_view().unwrap();
        assert_eq!(published.key(), current);
        assert_eq!(published.payload.facts.title(), Some("current"));
        assert_eq!(published.output_generation, 0);
        let redraw = &app.registry.windows[&owner].redraw;
        assert_eq!(redraw.cause_generation(RedrawCause::Output), output);
        assert_eq!(redraw.cause_generation(RedrawCause::Expose), expose + 1);
        assert!(redraw.request_in_flight);
        let after = redraw.snapshot();
        app.handle_local_view_released(pane_id, ticket);
        assert_eq!(app.registry.windows[&owner].redraw.snapshot(), after);
        assert_eq!(app.registry.windows[&other].redraw.snapshot(), before_other);
        assert_eq!(window_redraw_requests(), requests + 1);
        assert!(token.load(Ordering::Acquire));
        assert!(events.try_recv().is_err());
    }
}

/// Install a running server with `config` and a placeholder endpoint, without binding anything,
/// and make the App's config agree with it.
pub(super) fn install_server(app: &mut App, config: McpConfig) -> Arc<McpShared> {
    let shared = McpShared::new(config.control, None);
    app.config.mcp = config;
    let owner = app.register_mcp_owner();
    app.services.mcp_server = Some(McpServer {
        shared: Arc::clone(&shared),
        endpoint: "test-endpoint".into(),
        _endpoint_guard: None,
        config,
        charges: HashMap::new(),
        owner,
        read_notice_due: false,
    });
    shared
}

/// The `[mcp]` values with the server on at `control`.
pub(super) fn enabled(control: McpControl) -> McpConfig {
    McpConfig { enabled: true, control, ..McpConfig::default() }
}

/// A queued `ListPanes` request with this admitting `generation` and `deadline`.
pub(super) fn request(
    generation: u64,
    deadline: Instant,
    closed: bool,
) -> (LoopRequest, std::sync::mpsc::Receiver<LoopReply>) {
    let (reply, answer) = sync_channel(1);
    let request = LoopRequest {
        call: LoopCall::ListPanes { include_memory: false },
        generation,
        deadline,
        closed: Arc::new(AtomicBool::new(closed)),
        session: crate::app::mcp::agents::AgentSessionId::next(),
        claim: crate::app::mcp::RequestClaim::default(),
        reply,
    };
    (request, answer)
}

/// The reply's refusal code, or `None` when the request ran.
pub(super) fn refusal(reply: &LoopReply) -> Option<&'static str> {
    match reply {
        LoopReply::Refused(code, _) => Some(code),
        _ => None,
    }
}

/// With the default config nothing starts, and new panes get no control endpoint.
#[test]
fn the_server_is_off_by_default() {
    let mut app = test_app();
    assert!(!app.config.mcp.enabled);
    app.reconcile_mcp();
    assert!(app.services.mcp_server.is_none());
    assert!(app.mcp_endpoint().is_none());
}

/// A reload that leaves `[mcp]` alone keeps the server and its generation, so a running
/// `wait_for` admitted under it continues.
#[test]
fn an_unchanged_reload_keeps_the_generation() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let before = shared.generation.load(Ordering::Acquire);
    app.reconcile_mcp();
    assert!(app
        .services
        .mcp_server
        .as_ref()
        .is_some_and(|server| Arc::ptr_eq(&server.shared, &shared)));
    assert_eq!(shared.generation.load(Ordering::Acquire), before);
}

/// A control change bumps the generation in place, so work admitted before it is dropped.
#[test]
fn a_control_change_revokes_queued_work() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let admitted = shared.generation.load(Ordering::Acquire);
    app.config.mcp = enabled(McpControl::Off);
    app.reconcile_mcp();
    assert_eq!(shared.control(), McpControl::Off);
    assert_ne!(shared.generation.load(Ordering::Acquire), admitted);

    let (queued, answer) = request(admitted, Instant::now() + Duration::from_secs(5), false);
    shared.inbox.lock().push(queued);
    app.drain_mcp_requests();
    assert_eq!(refusal(&answer.try_recv().unwrap()), Some("revoked"));
}

/// Disabling drops the server and stops its shared state, which ends every connection.
#[test]
fn disabling_stops_the_server() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    app.config.mcp = McpConfig::default();
    app.reconcile_mcp();
    assert!(app.services.mcp_server.is_none());
    assert!(shared.is_stopped());
}

/// A stale generation, a passed deadline and a closed client each get `revoked` without the
/// loop doing the work.
#[test]
fn stale_late_or_orphaned_requests_are_dropped() {
    let mut app = test_app();
    app.__test_seed_tab("one");
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let current = shared.generation.load(Ordering::Acquire);
    let later = Instant::now() + Duration::from_secs(5);
    let cases = [
        ("stale generation", request(current - 1, later, false)),
        ("passed deadline", request(current, Instant::now() - Duration::from_millis(1), false)),
        ("closed client", request(current, later, true)),
    ];
    for (label, (queued, answer)) in cases {
        shared.inbox.lock().push(queued);
        app.drain_mcp_requests();
        assert_eq!(refusal(&answer.try_recv().unwrap()), Some("revoked"), "{label}");
    }
}

/// A connection's question reaches the loop through the inbox and comes back with the pane's
/// handles; the main pane of the active tab is the active one.
#[test]
fn the_loop_resolves_panes_for_a_connection() {
    let mut app = test_app();
    let first = app.__test_seed_tab("one");
    let second = app.__test_seed_tab("two");
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let asker = {
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || {
            let call = super::super::CallScope::admit(&shared, &Arc::new(AtomicBool::new(false)));
            shared.ask(LoopCall::ListPanes { include_memory: false }, &call)
        })
    };
    // Without an event-loop proxy the test plays the loop: wait for the request, then drain.
    let deadline = Instant::now() + Duration::from_secs(5);
    while shared.inbox.lock().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    app.drain_mcp_requests();
    let LoopReply::Panes(entries, None) = asker.join().unwrap() else {
        panic!("expected panes");
    };
    let ids: Vec<u64> = entries.iter().map(|entry| entry.pane_id).collect();
    assert_eq!(ids, vec![first, second]);
    let positions: Vec<_> = entries.iter().map(|entry| entry.metadata.unwrap()).collect();
    assert_eq!(positions.iter().map(|position| position.tab_index).collect::<Vec<_>>(), vec![0, 1]);
    let active_tab = app.main_tabs().unwrap().active_index();
    assert!(positions.iter().all(|position| position.active == (position.tab_index == active_tab)));
}

/// A request for a pane that does not exist is refused with `pane_gone`.
#[test]
fn a_missing_pane_is_gone() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let (reply, answer) = sync_channel(1);
    shared.inbox.lock().push(LoopRequest {
        call: LoopCall::ResolvePane { pane_id: 999_999 },
        generation: shared.generation.load(Ordering::Acquire),
        deadline: std::time::Instant::now() + Duration::from_secs(5),
        closed: Arc::new(AtomicBool::new(false)),
        session: crate::app::mcp::agents::AgentSessionId::next(),
        claim: crate::app::mcp::RequestClaim::default(),
        reply,
    });
    app.drain_mcp_requests();
    assert_eq!(refusal(&answer.try_recv().unwrap()), Some("pane_gone"));
}

/// Connection buffers are charged to a process-level `Mcp` owner below the root, and the owner
/// and its charge are gone once the server stops.
#[test]
fn connection_buffers_are_charged_to_the_mcp_owner() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let owner = app
        .services
        .mcp_server
        .as_ref()
        .and_then(|server| server.owner.as_ref())
        .map(OwnerGuard::id);
    let owner = owner.expect("the owner registers");
    shared.hold_bytes(4096);
    shared.connections.store(1, Ordering::Release);
    app.charge_mcp_connections();
    let snapshot = app.governor.snapshot(owner).unwrap();
    assert_eq!(snapshot.owner_kind, OwnerKind::Mcp);
    assert_eq!(snapshot.owner_class_bytes[ResourceClass::ControlConnection], 4096);

    shared.release_bytes(4096);
    app.charge_mcp_connections();
    let snapshot = app.governor.snapshot(owner).unwrap();
    assert_eq!(snapshot.owner_class_bytes[ResourceClass::ControlConnection], 0);

    app.config.mcp = McpConfig::default();
    app.reconcile_mcp();
    assert!(app.governor.snapshot(owner).is_err(), "the owner outlived the server");
}

/// Every new pane gets its id; while a server runs it is also told where the server listens, and
/// without one it is not. The shell token is added by `arm_shell_token`, not here.
#[test]
fn new_panes_get_the_endpoint_while_a_server_runs() {
    let mut app = test_app();
    let names = |app: &App| -> Vec<String> {
        app.pane_control_env(5).into_iter().map(|(name, _)| name).collect()
    };
    assert_eq!(names(&app), vec!["SONICTERM_PANE_ID"]);
    install_server(&mut app, enabled(McpControl::Agent));
    assert_eq!(names(&app), vec!["SONICTERM_PANE_ID", "SONICTERM_CONTROL"]);
    assert!(app
        .pane_control_env(5)
        .contains(&("SONICTERM_CONTROL".to_owned(), "test-endpoint".to_owned())));
}

/// A connection notice queued by a connection thread is shown in the existing in-app
/// notification once the loop drains, with nobody waiting for a reply; a stopped server shows none.
#[test]
fn connection_notices_reach_the_notification() {
    let mut app = test_app();
    app.__test_seed_tab("one");
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    shared.notify("Agent connected: test".into());
    app.drain_mcp_requests();
    let bubble = app.main().and_then(|main| main.notification.clone()).expect("a notification");
    assert_eq!(bubble.message, "Agent connected: test");
    app.main_mut().unwrap().notification = None;
    shared.stop();
    shared.notify("Agent disconnected: test; 1 pane(s) left without an agent".into());
    app.drain_mcp_requests();
    assert!(app.main().unwrap().notification.is_none());
}

/// A tool that names one pane resolves exactly the entry `list_panes` shows for it, without
/// enumerating every pane: across a main window with split tabs, two child windows, a report
/// window holding a pane-shaped entry, and a leaf whose pane is mid-teardown, the resolver agrees
/// with the list for every pane, and returns nothing for the report window, the torn-down leaf
/// and an unknown id.
#[test]
fn resolving_one_pane_matches_its_listed_entry() {
    let mut app = test_app();
    app.__test_seed_tab("one");
    app.__test_split_active_right();
    app.__test_seed_tab("two");
    app.__test_split_active_right();
    let first_child = app.__test_seed_child_window(&["c1", "c2"]);
    let second_child = app.__test_seed_child_window(&["d1"]);
    let report_child = app.__test_seed_child_window(&["report"]);
    let report_pane = app.__test_child_active_pane(report_child).unwrap();
    app.registry.windows.get_mut(&report_child).unwrap().role =
        crate::app::WindowRole::MemoryReport;
    // A terminal window created after the report window keeps its creation-order index: the
    // report window's slot is skipped, not reused (main 0, children 1, 2, report 3, this one 4).
    let after_report = app.__test_seed_child_window(&["after"]);
    let after_pane = app.__test_child_active_pane(after_report).unwrap();
    let first_child_panes: Vec<_> =
        (0..2).map(|tab| app.registry.windows[&first_child].tab_states[tab].active_pane).collect();
    let main_second_tab = app.main().unwrap().tab_states[1].active_pane;
    // A leaf whose pane already left `panes`, as during teardown, is listed by neither path.
    let torn = app.__test_child_active_pane(second_child).unwrap();
    let removed = app.registry.windows.get_mut(&second_child).unwrap().panes.remove_for_test(&torn);
    assert!(removed.is_some());
    let listed = app.mcp_pane_entries();
    assert!(
        listed.len() >= 5,
        "the layout has panes in several windows and tabs: {}",
        listed.len()
    );
    assert!(
        listed.iter().any(|entry| entry.metadata.unwrap().window_index > 0),
        "child windows are listed"
    );
    // Explicit (window, tab) indices, independent of the ordering helper both paths share.
    let expected = [
        (main_second_tab, 0, 1),
        (first_child_panes[0], 1, 0),
        (first_child_panes[1], 1, 1),
        (after_pane, 4, 0),
    ];
    for (pane, window_index, tab_index) in expected {
        let position = app.mcp_pane_metadata(pane).expect("a terminal pane has a position");
        assert_eq!(
            (position.window_index, position.tab_index),
            (window_index, tab_index),
            "{pane}"
        );
        let entry = listed.iter().find(|entry| entry.pane_id == pane).expect("listed");
        let listed_position = entry.metadata.unwrap();
        assert_eq!(
            (listed_position.window_index, listed_position.tab_index),
            (window_index, tab_index)
        );
    }
    for entry in &listed {
        let resolved = app.mcp_resolve_pane(entry.pane_id).expect("a listed pane resolves");
        // Resolving one pane computes no position; the position helper agrees with the list.
        assert!(resolved.metadata.is_none(), "pane {}", entry.pane_id);
        assert_eq!(app.mcp_pane_metadata(entry.pane_id), entry.metadata, "pane {}", entry.pane_id);
        assert!(Arc::ptr_eq(&resolved.parser, &entry.parser), "the same pane's parser");
    }
    for absent in [report_pane, torn, 987_654] {
        assert!(app.mcp_resolve_pane(absent).is_none(), "pane {absent} is not a terminal pane");
        assert!(listed.iter().all(|entry| entry.pane_id != absent));
    }
}

/// Resolving one pane builds exactly one entry, where listing builds one per pane; counted while
/// resolving, so building every entry and discarding all but one (the old `find` over the list,
/// whose final reference counts look the same) fails here.
#[test]
fn resolving_one_pane_builds_only_its_entry() {
    let mut app = test_app();
    for title in ["one", "two", "three"] {
        app.__test_seed_tab(title);
        app.__test_split_active_right();
    }
    let built = || super::ENTRIES_BUILT.with(std::cell::Cell::get);
    let before_list = built();
    let listed = app.mcp_pane_entries();
    assert_eq!(built() - before_list, listed.len(), "the list builds one entry per pane");
    assert!(listed.len() >= 6);
    let target = listed[3].pane_id;
    let before_resolve = built();
    let resolved = app.mcp_resolve_pane(target).expect("a listed pane resolves");
    assert_eq!(built() - before_resolve, 1, "resolving builds only the named pane's entry");
    assert_eq!(resolved.pane_id, target);
}

/// A server running without `[mcp] read` shows the default-change notice once, only after a main
/// window exists; later calls show nothing more.
#[test]
fn an_unset_read_is_announced_once_after_a_window_exists() {
    let mut app = test_app();
    install_server(&mut app, enabled(McpControl::Agent));
    app.services.mcp_server.as_mut().unwrap().read_notice_due = true;
    // No main window yet: the notice waits.
    app.show_mcp_read_notice_if_due();
    assert!(app.services.mcp_server.as_ref().unwrap().read_notice_due);
    app.__test_seed_tab("first");
    app.show_mcp_read_notice_if_due();
    assert_eq!(app.__test_main_notification_message(), Some(READ_UNSET_NOTICE));
    assert!(!app.services.mcp_server.as_ref().unwrap().read_notice_due);
    app.main_mut().unwrap().notification = None;
    app.show_mcp_read_notice_if_due();
    assert_eq!(app.__test_main_notification_message(), None, "shown twice");
}

/// The notice names the actual default (agent-created panes, not "your own"), and an explicit
/// `read = "any"` is kept: only a missing key reads as `"agent"`.
#[test]
fn the_read_notice_wording_and_explicit_any() {
    assert!(READ_UNSET_NOTICE.contains("agent-created panes"));
    assert!(READ_UNSET_NOTICE.contains("read = \"any\""));
    let mut app = test_app();
    let mut config = enabled(McpControl::Agent);
    config.read = Some(sonicterm_cfg::config::McpRead::Any);
    let shared = install_server(&mut app, config);
    shared.set_read(config.read());
    assert_eq!(shared.read(), sonicterm_cfg::config::McpRead::Any);
}

/// The notice through the real lifecycle: a server started by `reconcile_mcp` without `read`
/// announces once when the first window appears; a reload that changes nothing says nothing more;
/// stopping and starting again (a restart) announces again; and an explicit `read` is never
/// announced, at start or on a restart.
#[cfg(unix)]
#[test]
fn the_read_notice_follows_start_reload_restart_and_explicit_keys() {
    // A fresh private directory the server creates itself, as it does its per-user one.
    let root = tempfile::tempdir().unwrap();
    let scratch = root.path().join("sonicterm");
    crate::app::mcp::endpoint_unix::TEST_ENDPOINT_DIR.set(Some(scratch.clone()));
    let mut app = test_app();
    let without_read = McpConfig { enabled: true, read: None, ..McpConfig::default() };
    app.config.mcp = without_read;
    app.reconcile_mcp();
    assert!(app.services.mcp_server.as_ref().expect("started").read_notice_due, "due at start");
    // The first main window shows it; the event loop calls this as that window appears.
    app.__test_seed_tab("first");
    app.show_mcp_read_notice_if_due();
    assert_eq!(app.__test_main_notification_message(), Some(READ_UNSET_NOTICE));
    // An unchanged reload keeps the server and says nothing more.
    app.main_mut().unwrap().notification = None;
    app.reconcile_mcp();
    app.show_mcp_read_notice_if_due();
    assert_eq!(app.__test_main_notification_message(), None, "a reload repeated it");
    // A restart (stop, then start without the key) announces again, at once since a window exists.
    app.config.mcp = McpConfig::default();
    app.reconcile_mcp();
    app.config.mcp = without_read;
    app.reconcile_mcp();
    assert_eq!(app.__test_main_notification_message(), Some(READ_UNSET_NOTICE));
    // An explicit read, at start or after a restart, is never announced.
    for read in [sonicterm_cfg::config::McpRead::Agent, sonicterm_cfg::config::McpRead::Any] {
        app.main_mut().unwrap().notification = None;
        app.config.mcp = McpConfig::default();
        app.reconcile_mcp();
        app.config.mcp = McpConfig { enabled: true, read: Some(read), ..McpConfig::default() };
        app.reconcile_mcp();
        assert!(!app.services.mcp_server.as_ref().unwrap().read_notice_due, "{read:?}");
        assert_eq!(app.__test_main_notification_message(), None, "{read:?} was announced");
    }
    app.config.mcp = McpConfig::default();
    app.reconcile_mcp();
    crate::app::mcp::endpoint_unix::TEST_ENDPOINT_DIR.set(None);
}

/// A pane outside the read scope is refused with the fix in the message itself, since a headless
/// agent never sees the notification.
#[test]
fn an_out_of_scope_refusal_names_the_fix() {
    let mut app = test_app();
    let pane_id = app.__test_seed_tab("user");
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    shared.set_read(sonicterm_cfg::config::McpRead::Agent);
    let (reply, answer) = std::sync::mpsc::sync_channel(1);
    shared.inbox.lock().push(crate::app::mcp::LoopRequest {
        call: crate::app::mcp::LoopCall::ResolvePane { pane_id },
        generation: shared.generation.load(std::sync::atomic::Ordering::Acquire),
        deadline: std::time::Instant::now() + Duration::from_secs(5),
        closed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        session: crate::app::mcp::agents::AgentSessionId::next(),
        claim: crate::app::mcp::RequestClaim::default(),
        reply,
    });
    app.drain_mcp_requests();
    match answer.recv().unwrap() {
        LoopReply::Refused(code, message) => {
            assert_eq!(code, "out_of_scope");
            assert!(message.contains("read = \"any\""), "{message}");
        }
        _ => panic!("the user's pane was not refused"),
    }
}

/// A tool that names one pane gets its handles without its UI position: no window is ordered and
/// the entry carries no metadata, while `list_panes` entries always do.
#[test]
fn resolving_one_pane_orders_no_windows() {
    let mut app = test_app();
    let pane_id = app.__test_seed_tab("one");
    app.__test_seed_child_window(&["child"]);
    WINDOW_ORDERS.with(|orders| orders.set(0));
    let entry = app.mcp_resolve_pane(pane_id).expect("the pane resolves");
    assert!(entry.metadata.is_none());
    assert_eq!(WINDOW_ORDERS.with(std::cell::Cell::get), 0, "resolving ordered the windows");
    assert!(app.mcp_pane_entries().iter().all(|entry| entry.metadata.is_some()));
}

/// A reload that changes only `max_connections` sets the limit for new connections and revokes
/// nothing: the generation a running wait was admitted under stays current.
#[test]
fn a_connection_limit_reload_revokes_nothing() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let before = shared.generation.load(std::sync::atomic::Ordering::Acquire);
    app.config.mcp.max_connections = 9;
    app.reconcile_mcp();
    assert_eq!(shared.generation.load(std::sync::atomic::Ordering::Acquire), before);
    assert_eq!(shared.connection_limit.load(std::sync::atomic::Ordering::Acquire), 9);
    // A control change still revokes.
    app.config.mcp.control = McpControl::Any;
    app.reconcile_mcp();
    assert_ne!(shared.generation.load(std::sync::atomic::Ordering::Acquire), before);
}

/// With a drain that yields after every request, eight queued notices take eight drains, each
/// re-queuing the rest; every notice frees its slot exactly once, so the count ends at zero and
/// never wraps.
#[test]
fn a_yielding_drain_frees_each_notice_once() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    for index in 0..8 {
        shared.notify(format!("notice {index}"));
    }
    super::super::dispatch::BUDGET_OVERRIDE.set(Some(Duration::ZERO));
    for drain in 1..=8 {
        app.drain_mcp_requests();
        assert_eq!(
            shared.pending_notices.load(Ordering::Acquire),
            8 - drain,
            "after drain {drain}"
        );
        // The drain posts no new wake-up: the flag the notices raised stays up through it, so no
        // user event can chain the next slice into this pass. Only `about_to_wait`, after the turn's
        // native input, posts one, and clears the flag once nothing waits.
        assert!(super::super::dispatch::wake_pending(&shared), "drain {drain}");
        shared.wake_for_backlog();
        assert_eq!(super::super::dispatch::wake_pending(&shared), drain < 8, "after drain {drain}");
    }
    super::super::dispatch::BUDGET_OVERRIDE.set(None);
    assert!(shared.inbox.lock().is_empty());
}

/// A re-queued request is checked again when its turn comes: one whose generation was revoked, or
/// whose deadline passed, while it waited is refused as `revoked` and never runs, and a later
/// request still runs.
#[test]
fn a_requeued_request_that_expired_or_was_revoked_never_runs() {
    let mut app = test_app();
    let shared = install_server(&mut app, enabled(McpControl::Agent));
    let queue = |pane_id: u64, deadline: Instant| {
        let (reply, answer) = sync_channel(1);
        let request = LoopRequest {
            call: LoopCall::ResolvePane { pane_id },
            generation: shared.generation.load(std::sync::atomic::Ordering::Acquire),
            deadline,
            closed: Arc::new(AtomicBool::new(false)),
            session: shared.sessions.open(),
            claim: crate::app::mcp::RequestClaim::default(),
            reply,
        };
        (request, answer)
    };
    // One request expires while it waits in the inbox after a yield.
    let (expiring, expired_answer) = queue(1, Instant::now() + Duration::from_millis(5));
    shared.requeue_front(vec![expiring]);
    std::thread::sleep(Duration::from_millis(10));
    app.drain_mcp_requests();
    assert!(matches!(expired_answer.try_recv(), Ok(LoopReply::Refused("revoked", _))));

    // Another waits while the server's generation is revoked by a control change.
    let (stale, stale_answer) = queue(2, Instant::now() + Duration::from_secs(5));
    shared.requeue_front(vec![stale]);
    shared.generation.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    app.drain_mcp_requests();
    assert!(matches!(stale_answer.try_recv(), Ok(LoopReply::Refused("revoked", _))));

    // A current request after both still runs.
    let (fresh, fresh_answer) = queue(3, Instant::now() + Duration::from_secs(5));
    shared.requeue_front(vec![fresh]);
    app.drain_mcp_requests();
    assert!(!matches!(fresh_answer.try_recv(), Ok(LoopReply::Refused("revoked", _))));
}
