//! Real bounded PTY admission with controlled, independently published worker generations.

use super::*;
use crate::app::{
    display_link::PacingMode,
    keyboard_protocol::{EncodedKey, HeldKey},
    mod_tests::{attach_idle_pty, input_test_app, input_test_windows, PtySubmissions},
    pane_publication::{PaneView, ViewProducer},
    pty_test_support::isolated,
    redraw::{
        redraw_dispatch_tests::{at_ms, fake_now, set_fake_now, test_base},
        FrameSettlement, RedrawCause,
    },
};
use winit::{event::Ime, keyboard::KeyCode};

// Own the real producer endpoint like a worker, but publish at deterministic points relative to writes.
fn prepare(
    app: &mut App,
    owner: WindowId,
    pane_id: u64,
    base: Instant,
) -> (ViewKey, ViewProducer<PaneView>) {
    set_fake_now(base);
    app.__test_set_dispatch_clock(fake_now);
    app.registry.frontmost_window = Some(owner);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.redraw.monitor_period = Duration::from_millis(10);
    let pane = window.panes.get_mut(&pane_id).unwrap();
    pane.read_identity.set_incarnation(pane.pty.as_ref().unwrap().incarnation());
    // Start a distinct display demand even when the fixture already has a workerless seed.
    pane.display_changed();
    let key = pane.display_key();
    pane.request_view(key);
    let mut producer = pane.view_producer.try_recv().unwrap();
    publish(app, pane_id, &mut producer, key, 0);
    let snapshot = app.snapshot_window_redraw_at(owner, base).unwrap();
    app.finish_window_redraw(owner, &snapshot, FrameSettlement::Presented, base);
    (key, producer)
}

// Only a taken replacement is a candidate, not the worker's newer atomic or an untaken slot.
fn publish(
    app: &mut App,
    pane_id: u64,
    producer: &mut ViewProducer<PaneView>,
    key: ViewKey,
    generation: u64,
) {
    let pane = app.registry.pane_mut(pane_id).unwrap();
    pane.output_generation.store(generation, Ordering::Release);
    producer.service_viewport(
        generation,
        |request| {
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut().freeze_view(request.top);
            let facts = parser.display_facts(&grid);
            Some(PaneView {
                grid,
                facts,
                overlay: None,
                recovery_proof: None,
                viewport_anchor: request.anchor,
                viewport_top_abs: request.top,
            })
        },
        || {},
    );
    assert_eq!(pane.take_ready_view(key).unwrap().output_generation, generation);
}

// Feed the real VT parser separately from input admission; incoming output need not be an echo.
fn output(app: &App, pane_id: u64, bytes: &[u8]) {
    app.registry.pane(pane_id).unwrap().parser.lock().advance(bytes);
}

fn key_write(pane: u64, bytes: Vec<u8>) -> (u64, EncodedKey) {
    (pane, EncodedKey { bytes, held: HeldKey::Legacy })
}

const PHYSICAL: PhysicalKey = PhysicalKey::Code(KeyCode::KeyA);

#[cfg(test)]
#[path = "pane_priority_tests_integration_tests.rs"]
mod pane_priority_tests_integration_tests;

// Accepted input survives a pure input frame, but only a post-write committed publication earns
// one non-streaming attempt. Neither a failed attempt nor an already held tick earns a second one.
#[test]
fn real_pty_active_keyboard_and_ime_need_a_new_commit_and_spend_once() {
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    for (index, (owner, pane_id)) in windows.into_iter().enumerate() {
        let base = test_base();
        let (key, mut producer) = prepare(&mut app, owner, pane_id, base);
        publish(&mut app, pane_id, &mut producer, key, 1);
        let submitted = PtySubmissions::start();
        app.mark_window_redraw(owner, RedrawCause::Input);
        if index == 0 {
            let delivered = app.dispatch_pressed_keys(
                owner,
                PHYSICAL,
                false,
                false,
                vec![key_write(pane_id, vec![b'a'])],
            );
            assert!(delivered.contains_key(&pane_id));
            let diagnostic = format!("{:?}", app.registry.windows[&owner].redraw.priority);
            assert_eq!(diagnostic, "PanePriority { pending: true }");
        } else {
            app.handle_window_ime(owner, Ime::Commit("a".into()));
        }
        assert_eq!(submitted.take(), vec![(pane_id, vec![b'a'])]);
        let snapshot = app.snapshot_window_redraw_at(owner, base).unwrap();
        app.finish_window_redraw(owner, &snapshot, FrameSettlement::Settled, base);
        set_fake_now(at_ms(base, 1));
        app.mark_window_redraw(owner, RedrawCause::Output);
        app.registry.pane(pane_id).unwrap().output_generation.store(2, Ordering::Release);
        if index != 0 {
            app.registry.windows.get_mut(&owner).unwrap().redraw.store_pacing(PacingMode::Link);
        }
        assert!(!app.admit_published_redraw(owner, pane_id, key));
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut producer, key, 2);
        assert!(!app.admit_window_redraw(owner), "guarded rendering stays paced");
        if index == 2 {
            let state = &mut app.registry.windows.get_mut(&owner).unwrap().redraw;
            state.link_live = Some(7);
            state.link_permit = Some(7);
            state.frame_counters = Some(Box::default());
        }
        assert!(app.admit_published_redraw(owner, pane_id, key), "owner {index}");
        if index == 2 {
            let state = &app.registry.windows[&owner].redraw;
            let counters = state.frame_counters.as_ref().unwrap();
            assert_eq!((counters.display_link_admissions, counters.display_link_fallbacks), (0, 0));
            assert!(state.link_permit.is_none());
        }
        let snapshot = app.snapshot_window_redraw_at(owner, fake_now()).unwrap();
        app.complete_window_redraw(owner, &snapshot, FrameSettlement::Failed);
        publish(&mut app, pane_id, &mut producer, key, 3);
        assert!(!app.admit_published_redraw(owner, pane_id, key));
    }
}

// An empty commit, unadmitted write, ordinary UI event, cleanup or receiver is not the source.
// A real refusal must stay observable and must not confer priority on unrelated output.
#[test]
fn real_pty_no_priority_for_empty_rejected_synthetic_or_broadcast_input() {
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    let (owner, pane_id) = windows[0];
    let (other, peer) = windows[1];
    let base = test_base();
    let (key, mut producer) = prepare(&mut app, owner, pane_id, base);
    set_fake_now(at_ms(base, 1));
    for (index, case) in
        ["input", "empty", "rejected", "synthetic", "cleanup", "receiver", "repeat", "agent"]
            .into_iter()
            .enumerate()
    {
        app.wait_for_input_queues();
        app.mark_window_redraw(owner, RedrawCause::Input);
        let keypress = |bytes| vec![key_write(pane_id, bytes)];
        match case {
            "input" => app.handle_window_ime(owner, Ime::Preedit(String::new(), None)),
            "empty" => {
                app.dispatch_pressed_keys(owner, PHYSICAL, false, false, keypress(Vec::new()));
            }
            "rejected" => {
                let bytes = vec![b'x'; sonicterm_io::pty::MAX_PTY_INPUT_MESSAGE_BYTES + 1];
                assert!(app
                    .dispatch_pressed_keys(owner, PHYSICAL, false, false, keypress(bytes))
                    .is_empty());
            }
            "synthetic" => {
                app.dispatch_pressed_keys(owner, PHYSICAL, false, true, keypress(vec![b'a']));
            }
            "cleanup" => {
                app.dispatch_terminal_key_writes(keypress(vec![b'b']), true);
            }
            "receiver" => {
                let writes = vec![key_write(peer, vec![b'c']), key_write(pane_id, vec![b'c'])];
                assert_eq!(
                    app.dispatch_pressed_keys(other, PHYSICAL, false, false, writes).len(),
                    2
                );
            }
            "repeat" => {
                app.dispatch_pressed_keys(owner, PHYSICAL, true, false, keypress(vec![b'd']));
            }
            _ => assert!(app.write_to_pane(pane_id, vec![b'e'], PtyInputSource::Agent)),
        }
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut producer, key, index as u64 + 1);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "{case}");
    }
}

// A silent write schedules no frame. A newer admitted write supersedes the old watermark;
// neither a same-generation replacement nor a sibling publication can spend the new request.
#[test]
fn real_pty_repeat_supersedes_watermark_and_sibling_keeps_its_deadline() {
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    let (owner, pane_id) = windows[0];
    let (other, sibling) = windows[1];
    let base = test_base();
    let (other_key, mut peer_worker) = prepare(&mut app, other, sibling, base);
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    let asks = || crate::app::window_state::window_redraw_requests();
    let before = asks();
    let press = || vec![key_write(pane_id, vec![b'a'])];
    let delivered = app.dispatch_pressed_keys(owner, PHYSICAL, false, false, press());
    assert_eq!(delivered.len(), 1);
    app.registry.windows.get_mut(&owner).unwrap().pty_pressed_keys.insert(PHYSICAL, delivered);
    assert_eq!(asks(), before);
    assert!(!app.registry.windows[&owner].redraw.has_pending());
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 7);
    assert_eq!(app.dispatch_pressed_keys(owner, PHYSICAL, true, false, press()).len(), 1);
    set_fake_now(at_ms(base, 1));
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    publish(&mut app, sibling, &mut peer_worker, other_key, 100);
    app.registry.windows.get_mut(&other).unwrap().redraw.store_pacing(PacingMode::Link);
    assert!(!app.admit_published_redraw(other, sibling, other_key));
    let deadline = app.registry.windows[&other].frame_deadline(Duration::from_millis(10), false);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 8);
    assert!(app.admit_published_redraw(owner, pane_id, key));
    assert_eq!(
        app.registry.windows[&other].frame_deadline(Duration::from_millis(10), false),
        deadline
    );
    assert_eq!(app.dispatch_pressed_keys(owner, PHYSICAL, true, false, press()).len(), 1);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 9);
    set_fake_now(at_ms(base, 2));
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    set_fake_now(deadline);
    assert!(app.admit_published_redraw(other, sibling, other_key));
}

// Attach another idle PTY to the active tab without starting an uncontrolled output worker.
fn split(app: &mut App, owner: WindowId, pane_id: u64) -> u64 {
    let sibling = next_pane_id();
    let parser =
        Parser::new_with_staging_pool(Grid::new(80, 24), None, app.capture_staging_pool.clone());
    let peer =
        PaneState::new_with_media_pool(Arc::new(Mutex::new(parser)), None, &app.inline_media_pool);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.panes.insert_for_test(sibling, peer);
    assert!(window.tab_states[0].tree.split(
        pane_id,
        sonicterm_cfg::keymap::Direction::Right,
        sibling
    ));
    attach_idle_pty(app, owner, sibling);
    sibling
}

// A sibling in the same visible split can advance arbitrarily far without satisfying a silent
// source. A previously completed but still uncommitted source batch is also below the fence.
#[test]
fn real_pty_same_window_flood_and_backlogged_publication_do_not_spend_priority() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let sibling = split(&mut app, owner, pane_id);
    let base = test_base();
    let (peer_key, mut peer) = prepare(&mut app, owner, sibling, base);
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    app.registry.pane(pane_id).unwrap().output_generation.store(9, Ordering::Release);
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    output(&app, sibling, b"flood");
    publish(&mut app, sibling, &mut peer, peer_key, 200);
    set_fake_now(at_ms(base, 1));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 9);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    assert!(!app.admit_published_redraw(owner, sibling, peer_key));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 10);
    assert!(!app.admit_published_redraw(owner, sibling, key));
    let stale = ViewKey { style_epoch: key.style_epoch + 1, ..key };
    assert!(!app.admit_published_redraw(owner, pane_id, stale));
    assert!(app.admit_published_redraw(owner, pane_id, key));
    assert_eq!(app.registry.pane(sibling).unwrap().observed_output_generation, 0);
}

// A tab round trip invalidates the held source even without an intervening admission. Once a
// fresh input is admitted, a failed presentation cannot reuse it after the rate limit clears.
#[test]
fn real_pty_activation_and_failure_prevent_replay_across_periods() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    app.__test_seed_tab("other");
    app.registry.windows.get_mut(&owner).unwrap().tabs.activate(0);
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.tabs.activate(1);
    window.tabs.activate(0);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    app.handle_window_ime(owner, Ime::Commit("b".into()));
    output(&app, pane_id, b"b");
    publish(&mut app, pane_id, &mut worker, key, 2);
    assert!(app.admit_published_redraw(owner, pane_id, key));
    let snapshot = app.snapshot_window_redraw_at(owner, base).unwrap();
    set_fake_now(at_ms(base, 10));
    app.complete_window_redraw(owner, &snapshot, FrameSettlement::Failed);
    publish(&mut app, pane_id, &mut worker, key, 3);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    app.handle_window_ime(owner, Ime::Commit("c".into()));
    output(&app, pane_id, b"c");
    publish(&mut app, pane_id, &mut worker, key, 4);
    assert!(app.admit_published_redraw(owner, pane_id, key));
}

// Each invalidation is isolated from time and output. Reissuing an identical request after
// withdrawal is still a different session, and local exit rewrites also advance the generation.
#[test]
fn real_pty_stale_view_and_local_rewrite_never_get_priority() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (mut key, mut worker) = prepare(&mut app, owner, pane_id, base);
    for (index, case) in
        ["focus", "topology", "request", "layout", "style", "viewport", "transfer", "local"]
            .into_iter()
            .enumerate()
    {
        app.wait_for_input_queues();
        app.handle_window_ime(owner, Ime::Commit("a".into()));
        // Every negative case starts with a live hint, not an obsolete key from the previous case.
        assert!(app.registry.windows[&owner].redraw.priority.pending.is_some(), "{case}");
        output(&app, pane_id, b"a");
        match case {
            "focus" => {
                app.handle_window_focus_changed(owner, false);
                app.handle_window_focus_changed(owner, true);
            }
            "topology" => app.mark_window_redraw(owner, RedrawCause::Topology),
            "request" => app.registry.pane_mut(pane_id).unwrap().deactivate_view(),
            "layout" => app.registry.pane(pane_id).unwrap().display_resized(),
            "style" => app.registry.pane(pane_id).unwrap().display_changed(),
            "viewport" => {
                app.registry.pane_mut(pane_id).unwrap().release_viewport();
            }
            "transfer" => {
                let pane = app.registry.pane_mut(pane_id).unwrap();
                pane.detach_display();
                pane.activate_display();
            }
            _ => {
                let pane = app.registry.pane_mut(pane_id).unwrap();
                pane.return_producer.try_send(worker).unwrap();
                pane.output_generation.fetch_add(1, Ordering::Release);
                assert!(pane.service_local_view());
                assert!(pane.take_ready_view(key).is_some());
                assert!(!app.admit_published_redraw(owner, pane_id, key));
                return;
            }
        }
        key = app.registry.pane(pane_id).unwrap().display_key();
        app.registry.pane_mut(pane_id).unwrap().request_view(key);
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "{case}");
    }
}

// The ordinary cap still applies to a silent PTY, metadata, or a cursor-only reply. None can
// spend the request before an actual cell at the captured edit point changes.
#[test]
fn real_pty_control_or_motion_before_visible_input_retains_the_opportunity() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    let submitted = PtySubmissions::start();
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    assert_eq!(submitted.take(), vec![(pane_id, vec![b'a'])]);
    let asks = crate::app::window_state::window_redraw_requests();
    for (index, bytes) in
        [b"".as_slice(), b"\x1b]2;status\x07", b"\x1b[C", b"\x1b[D"].into_iter().enumerate()
    {
        output(&app, pane_id, bytes);
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "nonvisual step {index}");
        assert!(app.registry.windows[&owner].redraw.priority.pending.is_some());
    }
    assert_eq!(crate::app::window_state::window_redraw_requests(), asks);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 5);
    assert!(app.admit_published_redraw(owner, pane_id, key));
}

// The publication must be a narrow, visible edit at the old cursor, not another line, a
// repaint of existing content, a concealed glyph, a background change or an ambiguous burst.
#[test]
fn real_pty_unrelated_same_pane_edits_and_ambiguous_input_stay_paced() {
    if isolated() {
        return;
    }
    let cases: &[(&str, &[u8], &str, &[u8])] = &[
        ("other row", b"", "a", b"\x1b[2;1Hx\x1b[1;2H"),
        ("other column", b"", "a", b"\x1b[9Gx\x1b[2G"),
        ("background", b"", "a", b"\x1b[41m "),
        ("same text", b"a\r", "a", b"a"),
        ("concealed", b"", "a", b"\x1b[8ma"),
        ("extra edit", b"", "a", b"ab\x08"),
        ("cursor hidden", b"\x1b[?25l", "a", b"a"),
        ("wrapped", b"\x1b[80G", "ab", b"ab"),
        ("alternate", b"\x1b[?1049h", "a", b"a"),
        ("alternate round trip", b"", "a", b"\x1b[?1049h\x1b[?1049la"),
        ("non-ASCII", b"", "你", "你".as_bytes()),
        ("input control", b"", "\r", b"a"),
        ("empty IME", b"", "", b"a"),
    ];
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    for (index, &(case, setup, input, reply)) in cases.iter().enumerate() {
        app.wait_for_input_queues();
        output(&app, pane_id, b"\x1b[?1049l\x1b[?25h\x1b[0m\x1b[2J\x1b[H");
        output(&app, pane_id, setup);
        let generation = index as u64 * 2 + 1;
        publish(&mut app, pane_id, &mut worker, key, generation);
        app.handle_window_ime(owner, Ime::Commit(input.to_owned()));
        output(&app, pane_id, reply);
        publish(&mut app, pane_id, &mut worker, key, generation + 1);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "{case}");
    }
}

// Exercise the queue seam without synthesizing a native key. An accepted Enter releases the
// live viewport even when the offset does not move; its control bytes are not a visible edit.
#[test]
fn real_pty_enter_at_live_tail_never_arms_stale_geometry() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    let enter = PhysicalKey::Code(KeyCode::Enter);
    let routes = app.dispatch_pressed_keys(
        owner,
        enter,
        false,
        false,
        vec![key_write(pane_id, vec![b'\r'])],
    );
    assert_eq!(routes.len(), 1);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.pty_pressed_keys.insert(enter, routes);
    let pane = window.panes.get_mut(&pane_id).unwrap();
    assert!(!pane.release_viewport());
    assert_eq!(pane.viewport_anchor.write_generation(), key.viewport_write + 1);
    // Enter reissues the live-tail viewport even when the top did not move. Check the
    // actual replacement, not just the obsolete key that cannot qualify for priority.
    let replacement = pane.display_key();
    assert_ne!(replacement, key);
    assert!(window.redraw.priority.pending.is_none());
    output(&app, pane_id, b"\r\n");
    publish(&mut app, pane_id, &mut worker, replacement, 1);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    assert!(!app.admit_published_redraw(owner, pane_id, replacement));
}

// Even a coherent, currently requested scrollback projection cannot show the terminal echo.
// Releasing it for Enter must still follow the tail; neither control records printable intent.
#[test]
fn real_pty_pinned_history_and_enter_require_ordinary_pacing() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    output(&app, pane_id, &b"history\r\n".repeat(32));
    app.registry.pane_mut(pane_id).unwrap().pin_viewport_top(Some(0));
    let (mut key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    let enter = PhysicalKey::Code(KeyCode::Enter);
    for (index, repeat) in [false, true].into_iter().enumerate() {
        let routes = app.dispatch_pressed_keys(
            owner,
            enter,
            repeat,
            false,
            vec![key_write(pane_id, vec![b'\r'])],
        );
        assert_eq!(routes.len(), 1);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert!(window.redraw.priority.pending.is_none());
        if !repeat {
            window.pty_pressed_keys.insert(enter, routes);
            let pane = window.panes.get_mut(&pane_id).unwrap();
            assert!(pane.release_viewport());
            key.viewport_write = pane.viewport_anchor.write_generation();
            pane.request_view(key);
        }
        output(&app, pane_id, b"\r\n");
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 2);
        assert!(!app.admit_published_redraw(owner, pane_id, key));
    }
}

// An ordinary command can run without echo. Expiration is passive and never schedules a timer,
// authorizes the next visible edit or leaves an output wake in the producer's channel.
#[test]
fn real_pty_silent_input_never_adds_a_wake_or_revives_after_expiry() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    worker.wakeups().try_recv().unwrap();
    let before = crate::app::window_state::window_redraw_requests();
    let submitted = app.dispatch_pressed_keys(
        owner,
        PHYSICAL,
        false,
        false,
        vec![key_write(pane_id, vec![b'a'])],
    );
    assert_eq!(submitted.len(), 1);
    set_fake_now(base + SYNC_OUTPUT_TIMEOUT);
    app.service_redraw_due(fake_now());
    assert_eq!(crate::app::window_state::window_redraw_requests(), before);
    assert!(worker.wakeups().is_empty());
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert!(!window.redraw.has_pending());
    assert!(!window.redraw.deferred);
    window.stream_clock = fake_now();
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    assert!(app.registry.windows[&owner].redraw.priority.pending.is_none());
}

// Neither transient software mode nor a topology round trip may revive an earlier input.
// Hold the ViewKey fixed so a fast split/close tests the live tab tree revision, not the key.
#[test]
fn real_pty_software_and_split_close_round_trips_revoke_input() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    for (index, case) in ["split", "software", "recovery"].into_iter().enumerate() {
        app.handle_window_ime(owner, Ime::Commit("a".into()));
        match case {
            "software" => {
                app.set_software_render_degrade(true);
                app.set_software_render_degrade(false);
            }
            "split" => {
                let tab = &mut app.registry.windows.get_mut(&owner).unwrap().tab_states[0];
                let sibling = next_pane_id();
                assert!(tab.tree.split(pane_id, sonicterm_cfg::keymap::Direction::Right, sibling));
                tab.active_pane = sibling;
                assert!(tab.tree.close(sibling));
                tab.active_pane = pane_id;
            }
            _ => app.mark_window_redraw(owner, RedrawCause::DeviceRecovered),
        }
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "{case}");
    }
}

// Status focus is independent of the terminal's normal owner lookup. Returning to the
// terminal before a frame must not restore the privilege held before accessibility took focus.
#[test]
fn real_pty_status_focus_and_overlay_ownership_do_not_borrow_input() {
    use sonicterm_cfg::status_line::StatusSegmentId;
    use sonicterm_gpu::status_strip::{PresentedStatusSegment, StripHit};
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    app.accessibility.entry(owner).or_default();
    let segment = StatusSegmentId::Mem;
    app.registry.windows.get_mut(&owner).unwrap().status_strip = Some(StripHit {
        top: 500.0,
        height: 20.0,
        segments: vec![PresentedStatusSegment { id: segment, x: 0.0, width: 40.0, click: None }],
    });
    for (index, case) in
        ["status", "status round trip", "palette", "search", "copy"].into_iter().enumerate()
    {
        app.wait_for_input_queues();
        app.handle_window_ime(owner, Ime::Commit("a".into()));
        match case {
            "palette" => app.toggle_command_palette(),
            "search" => {
                app.registry.windows.get_mut(&owner).unwrap().tab_states[0].search =
                    Some(sonicterm_ui::search::SearchState::new())
            }
            "copy" => {
                app.registry.windows.get_mut(&owner).unwrap().copy_mode =
                    Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)))
            }
            _ => {
                app.set_status_focus(owner, segment);
                assert_eq!(app.accessibility[&owner].focus, Some(segment));
                if case == "status round trip" {
                    app.end_status_focus(owner);
                }
            }
        }
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "{case}");
        app.end_status_focus(owner);
        if app.__test_palette_open() {
            app.toggle_command_palette();
        }
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.tab_states[0].search = None;
        window.copy_mode = None;
    }
}

// A stale input cannot acquire priority by regaining focus, changing field ownership or
// rewriting the viewport without updating the worker's demand yet.
#[test]
fn real_pty_nonfrontmost_inactive_hidden_and_drifted_views_stay_paced() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let sibling = split(&mut app, owner, pane_id);
    let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    for (index, case) in
        ["background", "inactive", "hidden", "stopped", "field", "stale"].into_iter().enumerate()
    {
        app.wait_for_input_queues();
        if case == "background" {
            app.registry.frontmost_window = None;
        }
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.hidden = case == "hidden";
        if case == "inactive" {
            window.tab_states[0].active_pane = sibling;
        }
        if case == "stopped" {
            window.redraw.stopped_generation = Some(1);
        }
        if case == "stale" {
            window.panes[&pane_id].output_generation.fetch_add(1, Ordering::Release);
        }
        assert!(app.write_source_input(owner, pane_id, vec![b'a'], None));
        app.registry.frontmost_window = Some(owner);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.hidden = false;
        window.redraw.stopped_generation = None;
        window.tab_states[0].active_pane = pane_id;
        if case == "field" {
            window.panes.get_mut(&pane_id).unwrap().viewport_top_abs = Some(0);
        }
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, index as u64 * 2 + 2);
        assert!(!app.admit_published_redraw(owner, pane_id, key), "{case}");
        app.registry.pane_mut(pane_id).unwrap().viewport_top_abs = None;
    }
}

// IME fan-out still delivers to a live receiver. A held key sent to that receiver before it
// became active cannot borrow a second key's source credentials, including after its release.
#[test]
fn real_pty_two_held_keys_never_promote_a_broadcast_receiver() {
    use sonicterm_cfg::keymap::BroadcastScope;
    use sonicterm_ui::broadcast::BroadcastState;
    if isolated() {
        return;
    }
    let (mut app, owner, source) = input_test_app();
    let peer = split(&mut app, owner, source);
    let base = test_base();
    let (peer_key, mut worker) = prepare(&mut app, owner, peer, base);
    let (_source_key, _source_worker) = prepare(&mut app, owner, source, base);
    app.interaction.broadcast =
        BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
    let submitted = PtySubmissions::start();
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    assert_eq!(submitted.take(), vec![(source, vec![b'a']), (peer, vec![b'a'])]);
    output(&app, peer, b"a");
    publish(&mut app, peer, &mut worker, peer_key, 1);
    assert!(!app.admit_published_redraw(owner, peer, peer_key));
    let writes = || vec![key_write(source, vec![b'a']), key_write(peer, vec![b'a'])];
    let routes = app.dispatch_pressed_keys(owner, PHYSICAL, false, false, writes());
    assert_eq!(routes.len(), 2);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.pty_pressed_keys.insert(PHYSICAL, routes);
    let change = window.begin_pane_focus_change(peer).unwrap();
    window.finish_pointer_pane_focus_change(change);
    let second = PhysicalKey::Code(KeyCode::KeyB);
    let routes =
        app.dispatch_pressed_keys(owner, second, false, false, vec![key_write(peer, vec![b'b'])]);
    assert_eq!(routes.len(), 1);
    app.registry.windows.get_mut(&owner).unwrap().pty_pressed_keys.insert(second, routes);
    output(&app, peer, b"b");
    publish(&mut app, peer, &mut worker, peer_key, 2);
    assert!(app.admit_published_redraw(owner, peer, peer_key));
    for generation in [3, 4] {
        app.wait_for_input_queues();
        let now = at_ms(base, generation * 10);
        set_fake_now(now);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.stream_clock = now;
        if generation == 4 {
            window.pty_pressed_keys.remove(&second);
            window.redraw.priority.release();
        }
        let repeated = app.dispatch_pressed_keys(owner, PHYSICAL, true, false, writes());
        assert_eq!(repeated.len(), 2);
        output(&app, peer, b"a");
        publish(&mut app, peer, &mut worker, peer_key, generation);
        assert!(!app.admit_published_redraw(owner, peer, peer_key));
    }
}

// Enter and leave each real input owner without a redraw in between. Both window roles must
// discard the old edit and held-key privilege even when the active pane never changes.
#[test]
fn real_pty_priority_owner_round_trips_revoke_the_edit_and_press() {
    use winit::keyboard::{Key, NamedKey};
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    let mut revived = Vec::new();
    for (owner, pane_id) in windows.into_iter().take(2) {
        let base = test_base();
        let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
        for (index, case) in
            ["palette", "tabs", "search", "copy", "quick", "preedit"].into_iter().enumerate()
        {
            app.wait_for_input_queues();
            let now = at_ms(base, index as u64 * 20);
            set_fake_now(now);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.stream_clock = now;
            window.pty_pressed_keys.clear();
            let routes = app.dispatch_pressed_keys(
                owner,
                PHYSICAL,
                false,
                false,
                vec![key_write(pane_id, vec![b'a'])],
            );
            assert!(routes.contains_key(&pane_id));
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.pty_pressed_keys.insert(PHYSICAL, routes);
            assert!(
                window.redraw.priority.pending.is_some() && window.redraw.priority.press.is_some(),
                "{case}"
            );
            match case {
                "palette" | "tabs" => {
                    if case == "tabs" {
                        app.open_tab_selector(owner);
                    } else {
                        app.toggle_command_palette();
                    }
                    assert!(app.command_palette_owns_input(owner));
                    app.toggle_command_palette();
                }
                "search" => {
                    app.open_search();
                    assert!(app.search_handle_key_parts(
                        owner,
                        &Key::Named(NamedKey::Escape),
                        ModifiersState::empty(),
                        None,
                        None
                    ));
                }
                "copy" | "quick" => {
                    let kind = app.frontmost_kind();
                    if case == "quick" {
                        app.enter_quick_select_for_kind(kind);
                    } else {
                        app.enter_copy_mode_for_kind(kind);
                    }
                    let window = app.registry.windows.get_mut(&owner).unwrap();
                    assert_eq!(
                        window.copy_mode.as_ref().unwrap().quick_select.is_some(),
                        case == "quick"
                    );
                    window.set_copy_mode(None);
                }
                _ => {
                    app.handle_window_ime(owner, Ime::Preedit("composing".into(), None));
                    assert!(app.registry.windows[&owner].ime.is_composing());
                    app.handle_window_ime(owner, Ime::Preedit(String::new(), None));
                }
            }
            assert!(app.priority_terminal(owner));
            let priority = &app.registry.windows[&owner].redraw.priority;
            let retained = priority.pending.is_some() || priority.press.is_some();
            output(&app, pane_id, b"a");
            publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
            if app.admit_published_redraw(owner, pane_id, key) || retained {
                revived.push((owner, case));
            }
        }
    }
    assert!(revived.is_empty(), "stale priority after {revived:?}");
}

// A palette on a different window and an empty preedit are not changes of this terminal's owner.
#[test]
fn real_pty_priority_unrelated_overlay_and_empty_preedit_preserve_the_source() {
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    let (owner, pane_id) = windows[0];
    let (child, _) = windows[1];
    let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    app.open_tab_selector(child);
    assert!(app.command_palette_owns_input(child));
    app.toggle_command_palette();
    app.handle_window_ime(owner, Ime::Preedit(String::new(), None));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    assert!(app.admit_published_redraw(owner, pane_id, key));
}

// When two keys overlap, a repeat cannot renew priority. Only a successful active delivery
// supersedes the newer press's pending hint. Receiver writes and refusals leave it untouched.
#[test]
fn real_pty_priority_unprivileged_repeat_supersedes_only_after_active_admission() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let peer = split(&mut app, owner, pane_id);
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    let second = PhysicalKey::Code(KeyCode::KeyB);
    let submitted = PtySubmissions::start();
    for (index, case) in ["synthetic", "sibling", "rejected", "active"].into_iter().enumerate() {
        app.wait_for_input_queues();
        let now = at_ms(base, index as u64 * 20);
        set_fake_now(now);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.pty_pressed_keys.clear();
        window.stream_clock = now;
        let first = app.dispatch_pressed_keys(
            owner,
            PHYSICAL,
            false,
            false,
            vec![key_write(pane_id, vec![b'a']), key_write(peer, vec![b'a'])],
        );
        assert_eq!(first.len(), 2);
        app.registry.windows.get_mut(&owner).unwrap().pty_pressed_keys.insert(PHYSICAL, first);
        let latest = app.dispatch_pressed_keys(
            owner,
            second,
            false,
            false,
            vec![key_write(pane_id, vec![b'b'])],
        );
        assert!(latest.contains_key(&pane_id));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.pty_pressed_keys.insert(second, latest);
        assert!(window.redraw.priority.pending.is_some() && window.redraw.priority.press.is_none());
        assert_eq!(submitted.take().len(), 3);
        let mut writes = vec![key_write(peer, vec![b'a'])];
        if case != "sibling" {
            let bytes = if case == "rejected" {
                vec![b'x'; sonicterm_io::pty::MAX_PTY_INPUT_MESSAGE_BYTES + 1]
            } else {
                vec![b'a']
            };
            writes.push(key_write(pane_id, bytes));
        }
        let routes = app.dispatch_pressed_keys(owner, PHYSICAL, true, case == "synthetic", writes);
        assert!(routes.contains_key(&peer));
        assert_eq!(routes.contains_key(&pane_id), matches!(case, "synthetic" | "active"));
        assert_eq!(submitted.take().len(), routes.len());
        let keep = case != "active";
        assert_eq!(app.registry.windows[&owner].redraw.priority.pending.is_some(), keep, "{case}");
        output(&app, pane_id, b"b");
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
        assert_eq!(app.admit_published_redraw(owner, pane_id, key), keep, "{case}");
    }
}

// The last instant before expiry still qualifies. A second publication within the same
// period can pass on a real link tick, but that normal admission also spends its demand.
#[test]
fn real_pty_expiry_boundary_and_ordinary_link_spend() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    app.handle_window_ime(owner, Ime::Commit("ab".into()));
    output(&app, pane_id, b"ab");
    publish(&mut app, pane_id, &mut worker, key, 1);
    let before = base + SYNC_OUTPUT_TIMEOUT - Duration::from_nanos(1);
    set_fake_now(before);
    app.registry.windows.get_mut(&owner).unwrap().stream_clock = before;
    assert!(app.admit_published_redraw(owner, pane_id, key));
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 2);
    let state = &mut app.registry.windows.get_mut(&owner).unwrap().redraw;
    state.store_pacing(PacingMode::Link);
    state.link_live = Some(8);
    state.link_permit = Some(8);
    state.frame_counters = Some(Box::default());
    assert!(app.admit_published_redraw(owner, pane_id, key));
    let state = &app.registry.windows[&owner].redraw;
    assert_eq!(state.frame_counters.as_ref().unwrap().display_link_admissions, 1);
    assert!(state.priority.pending.is_none());
}

// Retry floors and sync holds run before the streaming exception. Only a still-live request may
// get through after the hold clears; expiry uses the same dispatch clock and adds no wake.
#[test]
fn real_pty_echo_obeys_retry_sync_software_and_expiry() {
    use crate::app::spawn_pane::{pack_sync_deadline, sync_word_of, SYNC_OUTPUT_TIMEOUT};
    use sonicterm_vt::vt::SyncState;
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    set_fake_now(at_ms(base, 1));
    app.registry.windows.get_mut(&owner).unwrap().redraw.timeout_pending = true;
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.redraw.timeout_pending = false;
    window.retry_not_before = Some(at_ms(base, 6));
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.retry_not_before = None;
    let pane = &window.panes[&pane_id];
    pane.sync_deadline_word.store(pack_sync_deadline(1, at_ms(base, 6)), Ordering::Relaxed);
    pane.sync_word
        .store(sync_word_of(SyncState { set: true, epoch: 1, resets: 0 }), Ordering::Release);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    app.registry.pane(pane_id).unwrap().sync_word.store(0, Ordering::Release);
    assert!(app.admit_published_redraw(owner, pane_id, key));
    let late = fake_now() + SYNC_OUTPUT_TIMEOUT;
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 2);
    set_fake_now(late);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.stream_clock = late;
    window.last_render = late;
    assert!(!app.admit_published_redraw(owner, pane_id, key));
    app.set_software_render_degrade(true);
    app.handle_window_ime(owner, Ime::Commit("a".into()));
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 3);
    assert!(!app.admit_published_redraw(owner, pane_id, key));
}
