//! Cross-check priority at real input, queued clipboard completion and admission boundaries.

use super::*;
use crate::app::clipboard_worker::{
    ClipboardSink, TargetOutcome, WriteRequest, WriteResult, INLINE_WRITE_LIMIT_BYTES,
};
use crate::app::{frame_counters::DeferRule, mod_tests::private_input_test_windows};
use sonicterm_ui::copy_mode::CopyModeState;
use winit::keyboard::{Key, NamedKey};

// The returned route is the same hold that native keyboard dispatch retains after admission.
fn press(app: &mut App, owner: WindowId, pane_id: u64) {
    let routes = app.dispatch_pressed_keys(
        owner,
        PHYSICAL,
        false,
        false,
        vec![key_write(pane_id, vec![b'a'])],
    );
    assert!(routes.contains_key(&pane_id));
    app.registry.windows.get_mut(&owner).unwrap().pty_pressed_keys.insert(PHYSICAL, routes);
    assert_eq!(priority(app, owner), (true, true));
}

fn priority(app: &App, owner: WindowId) -> (bool, bool) {
    let state = &app.registry.windows[&owner].redraw.priority;
    (state.pending.is_some(), state.press.is_some())
}

// Hold the first user copy so a short quick-select copy joins the production worker queue.
// No native clipboard is opened, including on platforms that normally copy inline.
struct RefusingSink(Arc<Mutex<()>>);

impl ClipboardSink for RefusingSink {
    fn write(&mut self, request: WriteRequest<'_>) -> WriteResult {
        let _gate = self.0.lock();
        assert!((request.gate)());
        WriteResult::each(request.targets, TargetOutcome::Refused)
    }
}

fn delayed_refusal(change_owner: bool) {
    let (mut app, owner, source) = input_test_app();
    let peer = split(&mut app, owner, source);
    app.registry.frontmost_window = Some(owner);
    app.__test_set_memory_clipboard("unchanged");
    output(&app, source, b"https://example.test/\r\n");
    let gate = Arc::new(Mutex::new(()));
    let held = gate.lock();
    let (wake, done) = crossbeam_channel::bounded(2);
    assert!(app.clip_state.domain.start_worker(
        Box::new(RefusingSink(Arc::clone(&gate))),
        None,
        Box::new(move || {
            let _ = wake.try_send(());
        }),
    ));
    assert!(app
        .copy_text_then("x".repeat(INLINE_WRITE_LIMIT_BYTES + 1), |_, written| assert!(!written)));
    app.enter_quick_select();
    let kept = app.registry.windows[&owner].copy_mode.clone().unwrap();
    let hint = kept.quick_select.as_ref().unwrap().hints[0].hint;
    app.priority_copy_key(owner, &Key::Character(hint.to_string().into()));
    assert!(app.registry.windows[&owner].copy_mode.is_none());
    assert_eq!(app.clip_state.domain.in_flight(), 2);
    let active = if change_owner { peer } else { source };
    if change_owner {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let change = window.begin_pane_focus_change(active).unwrap();
        window.finish_pointer_pane_focus_change(change);
    }
    let (key, mut worker) = prepare(&mut app, owner, active, test_base());
    press(&mut app, owner, active);
    drop(held);
    for _ in 0..2 {
        done.recv_timeout(Duration::from_secs(10)).expect("both clipboard completions");
    }
    app.drain_clipboard_completions();
    assert_eq!(app.clip_state.domain.in_flight(), 0);
    assert_eq!(app.__test_memory_clipboard().as_deref(), Some("unchanged"));
    assert_eq!(app.registry.windows[&owner].copy_mode.as_ref(), (!change_owner).then_some(&kept));
    let restored = priority(&app, owner);
    if !change_owner {
        app.priority_copy_key(owner, &Key::Named(NamedKey::Escape));
    }
    assert!(app.registry.windows[&owner].copy_mode.is_none());
    let dismissed = priority(&app, owner);
    output(&app, active, b"a");
    publish(&mut app, active, &mut worker, key, 1);
    let admitted = app.admit_published_redraw(owner, active, key);
    let expected = (change_owner, change_owner);
    assert_eq!((restored, dismissed, admitted), (expected, expected, change_owner));
}

// A refusal on the original pane must revoke both privileges before any intervening redraw,
// even when the restored quick-select mode is dismissed immediately.
#[test]
fn real_pty_priority_delayed_refusal_revokes_same_owner() {
    if isolated() {
        return;
    }
    delayed_refusal(false);
}

// A stale completion cannot install a selection or cancel a newly focused pane's accepted input.
#[test]
fn real_pty_priority_delayed_refusal_preserves_different_owner() {
    if isolated() {
        return;
    }
    delayed_refusal(true);
}

// Ordinary entry provides the comparison for a restored copy mode on the same foreground pane.
#[test]
fn real_pty_priority_normal_copy_entry_revokes_before_escape() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
    press(&mut app, owner, pane_id);
    app.registry
        .windows
        .get_mut(&owner)
        .unwrap()
        .set_copy_mode(Some(CopyModeState::new_at((0, 0))));
    let entered = priority(&app, owner);
    app.priority_copy_key(owner, &Key::Named(NamedKey::Escape));
    let dismissed = priority(&app, owner);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    let admitted = app.admit_published_redraw(owner, pane_id, key);
    assert_eq!((entered, dismissed, admitted), ((false, false), (false, false), false));
}

// Change just the live identity, never the mailbox. Tab-position consent revocation leaves
// display identity intact, whereas either layout or style drift disqualifies the old candidate.
#[test]
fn real_pty_priority_checks_live_geometry_not_clipboard_consent() {
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    for ((owner, pane_id), case) in windows.into_iter().zip(["layout", "style", "clipboard"]) {
        let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
        press(&mut app, owner, pane_id);
        let pane = app.registry.pane(pane_id).unwrap();
        let request = pane.publication.requested_view().unwrap();
        let consent = pane.read_identity.owner_epoch();
        match case {
            "layout" => pane.display_resized(),
            "style" => pane.display_changed(),
            _ => pane.read_identity.bump_owner(),
        }
        let compatible = case == "clipboard";
        assert_eq!(pane.display_key() == key, compatible);
        assert_eq!(pane.read_identity.owner_epoch() != consent, compatible);
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, 1);
        let pane = app.registry.pane(pane_id).unwrap();
        assert!(request.ptr_eq(&pane.publication.requested_view().unwrap()));
        assert_eq!(app.admit_published_redraw(owner, pane_id, key), compatible, "{case}");
    }
}

// A successful control or Enter supersedes an older edit without arming its own hint. An
// oversized key or IME commit cannot replace the admitted edit, even with a fresh key identity.
#[test]
fn real_pty_priority_supersession_depends_on_admission() {
    if isolated() {
        return;
    }
    let (mut app, owner, pane_id) = input_test_app();
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    for (index, case) in ["enter", "control", "refused key", "refused IME"].into_iter().enumerate()
    {
        app.wait_for_input_queues();
        let now = at_ms(base, index as u64 * 20);
        set_fake_now(now);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.stream_clock = now;
        window.pty_pressed_keys.clear();
        press(&mut app, owner, pane_id);
        let over = sonicterm_io::pty::MAX_PTY_INPUT_MESSAGE_BYTES + 1;
        let submitted = PtySubmissions::start();
        let keep = case.starts_with("refused");
        if case == "refused IME" {
            app.handle_window_ime(owner, Ime::Commit("z".repeat(over)));
        } else {
            let (code, bytes) = match case {
                "enter" => (KeyCode::Enter, vec![b'\r']),
                // Ctrl-B is a distinct control key without sending an interrupt to the idle shell.
                "control" => (KeyCode::KeyB, vec![2]),
                _ => (KeyCode::KeyZ, vec![b'z'; over]),
            };
            let delivered = app.dispatch_pressed_keys(
                owner,
                PhysicalKey::Code(code),
                false,
                false,
                vec![key_write(pane_id, bytes)],
            );
            assert_eq!(delivered.contains_key(&pane_id), !keep);
        }
        assert_eq!(submitted.take().is_empty(), keep, "{case}");
        assert_eq!(priority(&app, owner).0, keep, "{case}");
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, index as u64 + 1);
        assert_eq!(app.admit_published_redraw(owner, pane_id, key), keep, "{case}");
    }
}

// Admission may consume a scheduling hint, never the pane's output observation or dirty rows.
// Include live parser dirt newer than the committed projection on both sides of the decision.
#[test]
fn real_pty_priority_admission_is_not_settlement() {
    if isolated() {
        return;
    }
    let (mut app, windows) = input_test_windows();
    for ((owner, pane_id), eligible) in windows.into_iter().zip([true, false]) {
        let (key, mut worker) = prepare(&mut app, owner, pane_id, test_base());
        app.registry.pane(pane_id).unwrap().parser.lock().grid_mut().clear_dirty();
        press(&mut app, owner, pane_id);
        output(&app, pane_id, if eligible { b"a" } else { b"\x1b[2;1Hx" });
        publish(&mut app, pane_id, &mut worker, key, 1);
        output(&app, pane_id, b"\x1b[3;1Hy");
        let evidence = |app: &App| {
            let pane = app.registry.pane(pane_id).unwrap();
            let parser = pane.parser.lock();
            let grid = parser.grid();
            (
                pane.observed_output_generation,
                grid.dirty_generation(),
                grid.dirty_rows().collect::<Vec<_>>(),
            )
        };
        let before = evidence(&app);
        assert_eq!(before.0, 0);
        // Grid::goto damages both the departure and arrival rows of each cursor move.
        assert_eq!(before.2, if eligible { vec![0, 2] } else { vec![0, 1, 2] });
        assert_eq!(app.admit_published_redraw(owner, pane_id, key), eligible);
        assert_eq!(evidence(&app), before);
    }
}

// Count only admission, not dispatch of the key that created the demand.
fn admit_installed(app: &mut App, owner: WindowId) -> bool {
    thread_local! {
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    READS.set(0);
    app.__test_set_dispatch_clock(|| {
        READS.set(READS.get() + 1);
        fake_now()
    });
    let admitted = app.admit_installed_redraw(owner);
    app.__test_set_dispatch_clock(fake_now);
    assert_eq!(READS.get(), 1);
    admitted
}

// A worker take updates the mailbox. The UI separately installs the accepted display key.
fn install(app: &mut App, pane_id: u64, key: ViewKey) {
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let taken = Arc::clone(pane.committed_view(key).unwrap());
    pane.install_display_view(&taken);
    assert_eq!(pane.display_key(), key);
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), &taken));
    assert!(Arc::downgrade(taken.request()).ptr_eq(&pane.publication.requested_view().unwrap()));
}

struct Link;
impl crate::app::display_link::DisplayLinkSource for Link {
    fn set_running(&mut self, _: bool) {}
    fn set_preferred_period(&mut self, _: Duration) {}
}

// Two admitted writes can share a clock reading. Replacing the lease must preserve the
// new stamp on the same signal, and must retire it when another source takes over.
#[test]
fn foreground_echo_replacement_at_the_same_instant_tracks_the_new_source() {
    let mut priority = PanePriority::default();
    let first = Arc::new(PaneSignal::default());
    let second = Arc::new(PaneSignal::default());
    let now = test_base();
    for signal in [&first, &second, &second] {
        let (stamp, _) = signal.arm_input_flush(now);
        priority.replace_flush(Some((Arc::downgrade(signal), stamp)));
    }
    let read = now + Duration::from_micros(1);
    assert!(!first.take_input_flush(read));
    assert!(second.take_input_flush(read));
}

// Geometry drift invalidates the visual prediction, not the accepted foreground write.
#[test]
fn foreground_echo_own_redraw_can_reject_a_visual_edit_without_cancelling_the_flush() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    let (owner, pane_id) = windows[0];
    let base = test_base();
    let (key, _worker) = prepare(&mut app, owner, pane_id, base);
    install(&mut app, pane_id, key);
    press(&mut app, owner, pane_id);
    app.registry.pane(pane_id).unwrap().display_changed();
    app.mark_window_redraw(owner, RedrawCause::Input);
    assert!(admit_installed(&mut app, owner));
    assert_eq!(priority(&app, owner), (false, false));
    assert!(app
        .registry
        .pane(pane_id)
        .unwrap()
        .change_signal
        .take_input_flush(base + Duration::from_micros(1)));
}

// At exactly one period since presentation, an idle link can lead without a tick.
// With the same clock and an existing pacing request the edit waits for that permit.
#[test]
fn foreground_echo_link_idle_and_pending_at_the_same_period_boundary() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    for ((owner, pane_id), pending) in windows.into_iter().zip([false, true]) {
        let base = test_base();
        let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
        install(&mut app, pane_id, key);
        app.install_display_link(owner, Box::new(Link));
        if pending {
            set_fake_now(at_ms(base, 1));
            app.mark_window_redraw(owner, RedrawCause::Output);
            assert!(!admit_installed(&mut app, owner));
            app.sync_display_links();
        }
        set_fake_now(at_ms(base, 10));
        press(&mut app, owner, pane_id);
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, 1);
        install(&mut app, pane_id, key);
        app.mark_window_redraw(owner, RedrawCause::Output);
        assert_eq!(admit_installed(&mut app, owner), !pending, "pending={pending}");
        if pending {
            assert!(priority(&app, owner).0);
            let live = app.registry.windows[&owner].redraw.link_live.unwrap();
            app.handle_display_link_tick(owner, live, fake_now());
            assert!(admit_installed(&mut app, owner));
        }
        assert!(!priority(&app, owner).0);
    }
}

// A focused edit following a sibling's tick is not an extra drawable. Newer publications
// share the next tick, which presents the latest generation of both panes together.
#[test]
fn foreground_echo_shares_the_next_display_link_slot_with_streaming_publications() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    for (owner, sibling) in windows.into_iter().take(2) {
        let active = split(&mut app, owner, sibling);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let change = window.begin_pane_focus_change(active).unwrap();
        window.finish_pointer_pane_focus_change(change);
        let base = test_base();
        let (peer_key, mut peer) = prepare(&mut app, owner, sibling, base);
        install(&mut app, sibling, peer_key);
        let (key, mut worker) = prepare(&mut app, owner, active, base);
        install(&mut app, active, key);
        app.install_display_link(owner, Box::new(Link));
        let mut presented = 0;
        for generation in 1..=6 {
            set_fake_now(at_ms(base, generation + 8));
            output(&app, sibling, b"s");
            publish(&mut app, sibling, &mut peer, peer_key, generation);
            install(&mut app, sibling, peer_key);
            app.mark_window_redraw(owner, RedrawCause::Output);
            if generation == 3 {
                press(&mut app, owner, active);
                output(&app, active, b"a");
                publish(&mut app, active, &mut worker, key, 1);
                install(&mut app, active, key);
            }
            if generation == 2 {
                let live = app.registry.windows[&owner].redraw.link_live.unwrap();
                app.handle_display_link_tick(owner, live, fake_now());
            }
            if admit_installed(&mut app, owner) {
                let snapshot = app.snapshot_window_redraw_at(owner, fake_now()).unwrap();
                app.complete_window_redraw(owner, &snapshot, FrameSettlement::Presented);
                presented += 1;
            }
            app.sync_display_links();
        }
        assert_eq!(presented, 1, "one presentation in the display interval");
        assert!(priority(&app, owner).0);
        set_fake_now(at_ms(base, 20));
        let live = app.registry.windows[&owner].redraw.link_live.unwrap();
        app.handle_display_link_tick(owner, live, fake_now());
        assert!(admit_installed(&mut app, owner));
        assert!(!priority(&app, owner).0);
        let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
        let frame = app.capture_display_frame(owner, outer).unwrap().unwrap();
        assert_eq!(frame.entries.len(), 2);
        for entry in &frame.entries {
            assert_eq!(entry.view.output_generation, if entry.id == active { 1 } else { 6 });
        }
    }
}

// At the same instant and with the same edit, only UI installation permits early admission.
// Neither owner may collect live sources, start a callback or acknowledge output here.
#[test]
fn real_pty_installed_new_key_requires_ui_install_without_settlement() {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    for (owner, pane_id) in windows.into_iter().take(2) {
        let base = test_base();
        let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
        let pane = app.registry.pane(pane_id).unwrap();
        let parser = Arc::clone(&pane.parser);
        let images = Arc::clone(&pane.inline_images);
        parser.lock().grid_mut().clear_dirty();
        press(&mut app, owner, pane_id);
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, 1);
        app.mark_window_redraw(owner, RedrawCause::Output);
        let pane = app.registry.pane(pane_id).unwrap();
        assert_eq!(pane.committed_view(key).unwrap().output_generation, 1);
        assert!(pane.display_view().is_none());
        // Live output has moved away from the expected edit; only the frozen view matches.
        output(&app, pane_id, b"\x1b[3;1Hy");
        let live = parser.lock();
        let _media = images.lock();
        let generation = live.grid().dirty_generation();
        assert_eq!(live.grid().dirty_rows().collect::<Vec<_>>(), [0, 2]);
        set_fake_now(at_ms(base, 1));
        let totals = Arc::new(DispatchTotals::default());
        let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
        assert!(!admit_installed(&mut app, owner));
        assert_eq!(app.registry.windows[&owner].redraw.deferred_rule, Some(DeferRule::Streaming));
        assert_eq!(priority(&app, owner), (true, true));
        assert!(app.registry.pane(pane_id).unwrap().display_view().is_none());
        install(&mut app, pane_id, key);
        assert!(!app.admit_window_redraw(owner), "guarded rendering stays paced");
        assert_eq!(priority(&app, owner), (true, true));
        assert!(admit_installed(&mut app, owner));
        drop(scope);
        assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
        assert_eq!(priority(&app, owner), (false, true));
        let window = &app.registry.windows[&owner];
        let state = &window.redraw;
        assert_eq!(state.priority.last_attempt, Some(fake_now()));
        assert_eq!(state.attempt_causes, Some(state.snapshot()));
        assert!(state.attempt_started.is_none());
        assert!(state.cause_pending(RedrawCause::Output));
        assert_eq!(
            (window.last_render, window.stream_clock, state.last_present),
            (base, base, Some(base))
        );
        let pane = &window.panes[&pane_id];
        assert_eq!(pane.observed_output_generation, 0);
        assert_eq!(pane.output_generation.load(Ordering::Acquire), 1);
        assert!(!pane.publication.has_pending_clearance());
        assert_eq!(live.grid().dirty_generation(), generation);
        assert_eq!(live.grid().dirty_rows().collect::<Vec<_>>(), [0, 2]);
    }
}

// A flood in the first leaf cannot qualify the active second leaf. A later publication of
// the active leaf's installed key can, but timeout, contention and sync still win in order.
#[test]
fn real_pty_installed_same_key_obeys_higher_gates_and_active_leaf() {
    use crate::app::spawn_pane::{pack_sync_deadline, sync_word_of};
    use sonicterm_vt::vt::SyncState;
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    let (owner, sibling) = windows[1];
    let active = split(&mut app, owner, sibling);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let change = window.begin_pane_focus_change(active).unwrap();
    window.finish_pointer_pane_focus_change(change);
    let base = test_base();
    let (peer_key, mut peer) = prepare(&mut app, owner, sibling, base);
    install(&mut app, sibling, peer_key);
    let (key, mut worker) = prepare(&mut app, owner, active, base);
    install(&mut app, active, key);
    let initial = Arc::clone(app.registry.pane(active).unwrap().display_view().unwrap());
    press(&mut app, owner, active);
    output(&app, sibling, b"a");
    publish(&mut app, sibling, &mut peer, peer_key, 200);
    install(&mut app, sibling, peer_key);
    set_fake_now(at_ms(base, 1));
    assert!(!admit_installed(&mut app, owner));
    assert_eq!(priority(&app, owner), (true, true));
    output(&app, active, b"a");
    publish(&mut app, active, &mut worker, key, 1);
    install(&mut app, active, key);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let pane = &window.panes[&active];
    let current = pane.display_view().unwrap();
    assert!(Arc::ptr_eq(initial.request(), current.request()));
    assert!(initial.serial < current.serial);
    window.redraw.timeout_pending = true;
    window.retry_not_before = Some(at_ms(base, 6));
    pane.sync_deadline_word.store(pack_sync_deadline(1, at_ms(base, 6)), Ordering::Relaxed);
    pane.sync_word
        .store(sync_word_of(SyncState { set: true, epoch: 1, resets: 0 }), Ordering::Release);
    for rule in [DeferRule::Timeout, DeferRule::Contention, DeferRule::Sync] {
        assert!(!admit_installed(&mut app, owner));
        assert_eq!(priority(&app, owner), (true, true));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert_eq!(window.redraw.deferred_rule, Some(rule));
        assert!(window.redraw.priority.last_attempt.is_none());
        assert!(window.redraw.attempt_causes.is_none());
        match rule {
            DeferRule::Timeout => window.redraw.timeout_pending = false,
            DeferRule::Contention => window.retry_not_before = None,
            DeferRule::Sync => window.panes[&active].sync_word.store(0, Ordering::Release),
            DeferRule::Streaming => unreachable!(),
        }
    }
    assert!(admit_installed(&mut app, owner));
    assert_eq!(priority(&app, owner), (false, true));
    for pane_id in [sibling, active] {
        assert_eq!(app.registry.pane(pane_id).unwrap().observed_output_generation, 0);
    }
}

// A failed frame cannot replay the spent edit. Its later completion keeps streaming paced
// across the exact cooldown boundary for a second real press.
#[test]
fn real_pty_installed_spends_once_and_keeps_the_monitor_cooldown() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    let (owner, pane_id) = windows[0];
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    install(&mut app, pane_id, key);
    press(&mut app, owner, pane_id);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    install(&mut app, pane_id, key);
    set_fake_now(at_ms(base, 1));
    assert!(admit_installed(&mut app, owner));
    let snapshot = app.snapshot_window_redraw_at(owner, fake_now()).unwrap();
    set_fake_now(at_ms(base, 4));
    app.complete_window_redraw(owner, &snapshot, FrameSettlement::Failed);
    assert_eq!(priority(&app, owner), (false, true));
    assert!(!admit_installed(&mut app, owner));
    press(&mut app, owner, pane_id);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 2);
    install(&mut app, pane_id, key);
    set_fake_now(at_ms(base, 11) - Duration::from_nanos(1));
    assert!(!admit_installed(&mut app, owner));
    assert_eq!(priority(&app, owner), (true, true));
    set_fake_now(at_ms(base, 11));
    assert!(!app.admit_window_redraw(owner));
    assert!(admit_installed(&mut app, owner));
    assert_eq!(priority(&app, owner), (false, true));
    assert_eq!(app.registry.pane(pane_id).unwrap().observed_output_generation, 0);
}

// An installed view can stay drawable while style or demand changes. Neither a stale key
// nor a replacement request with identical fields may supply an early candidate.
#[test]
fn real_pty_installed_stale_style_and_reissued_request_stay_paced() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    // Repeat the same-key case with a fresh hold so timeout is its first admission decision.
    for ((owner, pane_id), (reissue, timeout)) in
        windows.into_iter().zip([(false, false), (true, false), (true, true)])
    {
        let base = test_base();
        let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
        press(&mut app, owner, pane_id);
        output(&app, pane_id, b"a");
        publish(&mut app, pane_id, &mut worker, key, 1);
        install(&mut app, pane_id, key);
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let installed = Arc::clone(pane.display_view().unwrap());
        if reissue {
            // Stage another top and restore it without taking a replacement publication.
            let mut staged = installed.request().as_ref().clone();
            staged.top = Some(0);
            pane.publication.request_viewport(staged);
            pane.request_view(key);
        } else {
            pane.display_changed();
        }
        let live = pane.publication.requested_view().unwrap().upgrade().unwrap();
        assert_eq!(live.key, key);
        assert_eq!(live.top, None);
        assert_eq!(pane.display_key() == key, reissue);
        assert_eq!(Arc::ptr_eq(&live, installed.request()), !reissue);
        assert!(Arc::ptr_eq(pane.display_view().unwrap(), &installed));
        set_fake_now(at_ms(base, 1));
        assert_eq!(priority(&app, owner), (true, true));
        if timeout {
            // The stale identity must revoke the edit and repeat hold before the higher gate wins.
            app.registry.windows.get_mut(&owner).unwrap().redraw.timeout_pending = true;
            assert!(!admit_installed(&mut app, owner));
            assert_eq!(app.registry.windows[&owner].redraw.deferred_rule, Some(DeferRule::Timeout));
            assert_eq!(priority(&app, owner), (false, false));
            app.registry.windows.get_mut(&owner).unwrap().redraw.timeout_pending = false;
        }
        assert!(!admit_installed(&mut app, owner));
        assert_eq!(priority(&app, owner), (false, false));
        let state = &app.registry.windows[&owner].redraw;
        assert_eq!(state.deferred_rule, Some(DeferRule::Streaming));
        assert!(state.priority.last_attempt.is_none());
        // Without a current candidate, ordinary timer pacing still admits a due frame.
        set_fake_now(at_ms(base, 10));
        assert!(admit_installed(&mut app, owner));
        assert!(app.registry.windows[&owner].redraw.priority.last_attempt.is_none());
    }
}

// The installed key alone cannot promote unrelated output, a background owner's edit,
// or an edit exactly at expiry. Keep streaming pressure live even at the late instant.
#[test]
fn real_pty_installed_preserves_edit_foreground_and_expiry_checks() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    for ((owner, pane_id), case) in windows.into_iter().zip(["edit", "background", "expiry"]) {
        let base = test_base();
        let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
        press(&mut app, owner, pane_id);
        output(&app, pane_id, if case == "edit" { b"\x1b[2;1Ha" } else { b"a" });
        publish(&mut app, pane_id, &mut worker, key, 1);
        install(&mut app, pane_id, key);
        set_fake_now(at_ms(base, 1));
        if case == "background" {
            app.registry.frontmost_window = Some(windows[0].0);
        } else if case == "expiry" {
            let late = base + SYNC_OUTPUT_TIMEOUT;
            set_fake_now(late);
            app.registry.windows.get_mut(&owner).unwrap().stream_clock = late;
        }
        assert_eq!(priority(&app, owner), (true, true), "{case}");
        assert!(!admit_installed(&mut app, owner), "{case}");
        // Only a mismatched edit leaves a live source eligible for another publication.
        let keep = case == "edit";
        assert_eq!(priority(&app, owner), (keep, keep), "{case}");
        let state = &app.registry.windows[&owner].redraw;
        assert_eq!(state.deferred_rule, Some(DeferRule::Streaming));
        assert!(state.priority.last_attempt.is_none());
        assert_eq!(app.registry.pane(pane_id).unwrap().observed_output_generation, 0);
    }
}

// Change only tab activation, without a topology notification or an intervening redraw.
// Returning to the exact installed edit cannot revive the source or its repeat privilege.
#[test]
fn real_pty_installed_tab_round_trip_revokes_priority() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    let (owner, pane_id) = windows[0];
    app.__test_seed_tab("other");
    app.registry.windows.get_mut(&owner).unwrap().tabs.activate(0);
    let base = test_base();
    let (key, mut worker) = prepare(&mut app, owner, pane_id, base);
    press(&mut app, owner, pane_id);
    output(&app, pane_id, b"a");
    publish(&mut app, pane_id, &mut worker, key, 1);
    install(&mut app, pane_id, key);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let installed = Arc::clone(window.panes[&pane_id].display_view().unwrap());
    let activation = window.tabs.activation();
    window.tabs.activate(1);
    assert_eq!(window.tabs.active_index(), 1);
    window.tabs.activate(0);
    assert_ne!(window.tabs.activation(), activation);
    assert_eq!(window.tab_states[window.tabs.active_index()].active_pane, pane_id);
    let pane = &window.panes[&pane_id];
    assert_eq!(pane.display_key(), key);
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), &installed));
    assert!(Arc::downgrade(installed.request()).ptr_eq(&pane.publication.requested_view().unwrap()));
    assert_eq!(app.registry.frontmost_window, Some(owner));
    assert_eq!(priority(&app, owner), (true, true));
    set_fake_now(at_ms(base, 1));
    assert!(!admit_installed(&mut app, owner));
    assert_eq!(priority(&app, owner), (false, false));
    let state = &app.registry.windows[&owner].redraw;
    assert_eq!(state.deferred_rule, Some(DeferRule::Streaming));
    assert!(state.priority.last_attempt.is_none());
}

// Software rendering keeps its frame limit, so typed input never draws ahead of it, but its echo is
// published at once instead of after a quiet wait. A write to a pane in a background window is not.
#[test]
fn foreground_echo_is_published_at_once_under_software_rendering() {
    if isolated() {
        return;
    }
    let (mut app, windows) = private_input_test_windows();
    app.set_software_render_degrade(true);
    let base = test_base();
    let read = base + Duration::from_micros(1);
    for (owner, pane_id) in windows {
        let (key, _worker) = prepare(&mut app, owner, pane_id, base);
        install(&mut app, pane_id, key);
        let other = windows.into_iter().find(|(id, _)| *id != owner).unwrap().0;
        for front in [other, owner] {
            app.registry.frontmost_window = Some(front);
            let (bytes, physical) = (vec![b'a'], Some(PHYSICAL));
            assert!(app.write_source_input(owner, pane_id, bytes, physical));
            assert!(!priority(&app, owner).0, "no edit may pass the software frame limit");
            let signal = &app.registry.pane(pane_id).unwrap().change_signal;
            assert_eq!(signal.take_input_flush(read), front == owner, "front {front:?}");
        }
    }
}

// Holding a key keeps the early publication for every repeat, also under software rendering, where
// no repeat has a verified edit. A second held key ends it.
#[test]
fn held_key_repeats_keep_publishing_at_once_under_software_rendering() {
    if isolated() {
        return;
    }
    for software in [false, true] {
        let (mut app, windows) = private_input_test_windows();
        app.set_software_render_degrade(software);
        let (owner, pane_id) = windows[0];
        let base = test_base();
        let (key, _worker) = prepare(&mut app, owner, pane_id, base);
        install(&mut app, pane_id, key);
        app.registry.frontmost_window = Some(owner);
        let read = at_ms(base, 50) + Duration::from_micros(1);
        let flushes =
            |app: &App| app.registry.pane(pane_id).unwrap().change_signal.take_input_flush(read);
        for repeat in [false, true, true] {
            app.wait_for_input_queues();
            let writes = vec![key_write(pane_id, vec![b'a'])];
            let routes = app.dispatch_pressed_keys(owner, PHYSICAL, repeat, false, writes);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.pty_pressed_keys.insert(PHYSICAL, routes);
            assert!(flushes(&app), "software {software}, repeat {repeat}");
        }
        app.wait_for_input_queues();
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let routes = window.pty_pressed_keys[&PHYSICAL].clone();
        window.pty_pressed_keys.insert(PhysicalKey::Code(KeyCode::KeyB), routes);
        let writes = vec![key_write(pane_id, vec![b'a'])];
        app.dispatch_pressed_keys(owner, PHYSICAL, true, false, writes);
        assert!(!flushes(&app), "software {software}: two held keys leave no sole source");
    }
}
