//! Recovery proof demand on idle, independently owned PTYs without a native renderer.

use super::*;
use crate::app::{
    mod_tests::{private_input_test_windows, InputTestApp},
    pty_test_support::isolated,
    RuntimeSmokeScenario,
};
use sonicterm_ui::pane::Rect;

struct Enrollment {
    app: InputTestApp,
    windows: [(WindowId, u64); 3],
    smoke: RuntimeSmokeState,
    probe: RecoveryProbe,
}

impl Enrollment {
    fn new() -> Self {
        let (mut app, windows) = private_input_test_windows();
        let mut smoke = RuntimeSmokeState::new(42);
        // Never submit a shell command or line terminator. Only write_output feeds the parser.
        smoke.command = b" ".to_vec();
        smoke.marker = MARKER.to_owned();
        smoke.scenario = RuntimeSmokeScenario::DeviceRecovery;
        smoke.phase = RuntimeSmokePhase::RecoveryReady;
        let mut probe = RecoveryProbe::new(Instant::now());
        probe.original_generation = 7;
        probe.stage = Stage::Capture;
        probe.child = Some(windows[1].0);
        for (owner, pane_id) in windows {
            // Installing the idle PTY changes the incarnation after synthetic seeding.
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.reconcile_display_views();
            let pane = &window.panes[&pane_id];
            let view = pane.display_view().unwrap();
            assert_eq!(view.key(), pane.display_key());
            assert!(view.request().recovery_marker.is_none());
            if owner != windows[2].0 {
                let pty = pane.pty.as_ref().unwrap();
                probe.panes.push(PaneProof {
                    window: owner,
                    pane: pane_id,
                    pid: pty.pid().unwrap(),
                    exit: pty.child_exit_probe(),
                    marker_rows: 0,
                    presented_generation: None,
                });
            }
        }
        Self { app, windows, smoke, probe }
    }

    // Match the proof tick: the driver has taken the probe out of the smoke state.
    fn send(&mut self) -> Result<(), RuntimeSmokeFailure> {
        self.app.send_recovery_markers(&self.smoke, &mut self.probe)
    }

    fn observe(&mut self, generation: u64) -> Result<bool, RuntimeSmokeFailure> {
        self.app.observe_recovery_markers(&self.smoke, &mut self.probe, generation)
    }

    // The proof owns the only strong lease. Neither demand nor a retained frame may extend it.
    fn scope(&self) -> std::sync::Weak<()> {
        let lease = self.probe.enrollment.as_ref().unwrap();
        assert!(!Arc::ptr_eq(lease, &self.probe.identity));
        assert_eq!(Arc::strong_count(lease), 1);
        let scope = Arc::downgrade(lease);
        for (proof, request) in self.probe.panes.iter().zip(self.requests()) {
            let marker = request.recovery_marker.as_ref().unwrap();
            assert_eq!((marker.pane, marker.text.as_ref()), (proof.pane, MARKER));
            assert!(scope.ptr_eq(marker.scope.as_ref().unwrap()));
        }
        scope
    }

    fn install(mut self) -> InputTestApp {
        self.smoke.recovery_probe = Some(self.probe);
        self.app.services.runtime_smoke = Some(self.smoke);
        self.app
    }

    fn requests(&self) -> [Arc<ViewRequest>; 3] {
        self.windows.map(|(owner, pane_id)| {
            let pane = &self.app.registry.windows[&owner].panes[&pane_id];
            pane.publication.requested_view().unwrap().upgrade().unwrap()
        })
    }

    // Each fresh PTY numbers its own admissions. Read the thread-local ticket immediately
    // after one inert draft per pane, rather than racing the writer's completion counters.
    fn next_tickets(&self) -> [u64; 3] {
        self.windows.map(|(owner, pane_id)| {
            let pane = &self.app.registry.windows[&owner].panes[&pane_id];
            pane.pty.as_ref().unwrap().send_draft_nonblocking(b" ".to_vec()).unwrap();
            sonicterm_io::pty::last_admitted_ticket()
        })
    }
}

// Only the two proof windows get input and marker demand. Neither another send nor a
// proof poll may spend or replace an already produced view, including the unrelated one.
#[test]
fn recovery_enrollment_send_arms_both_visible_roles_and_preserves_ready_views() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    let ordinary = test.requests();
    test.send().unwrap();
    test.probe.stage = Stage::Baseline;
    let enrolled = test.requests();
    assert_eq!(
        enrolled.each_ref().map(|request| request.recovery_marker.is_some()),
        [true, true, false]
    );
    assert!(Arc::ptr_eq(&ordinary[2], &enrolled[2]));
    for (owner, pane_id) in test.windows {
        let window = test.app.registry.windows.get_mut(&owner).unwrap();
        let pane = window.panes.get_mut(&pane_id).unwrap();
        write_output(pane, b"proof");
        assert!(pane.service_local_view());
    }
    assert_eq!(test.observe(7), Ok(false));
    for ((_, pane_id), request) in test.windows.into_iter().zip(&enrolled) {
        let pane = test.app.registry.pane(pane_id).unwrap();
        assert!(pane.publication.has_ready());
        assert!(pane.publication.requested_view().unwrap().ptr_eq(&Arc::downgrade(request)));
    }
    test.send().unwrap();
    assert_eq!(test.next_tickets(), [3, 3, 1]);
    for ((_, pane_id), request) in test.windows.into_iter().zip(enrolled) {
        let pane = test.app.registry.pane_mut(pane_id).unwrap();
        assert!(pane.publication.has_ready());
        // Take the existing credit directly: adoption must not rebuild a missing slot.
        let view = pane.take_ready_view(pane.display_key()).unwrap();
        assert!(Arc::ptr_eq(view.request(), &request));
        pane.install_display_view(&view);
    }
    test.smoke.recovery_probe = Some(test.probe);
    for (owner, pane_id) in test.windows {
        let window = &test.app.registry.windows[&owner];
        let frame =
            DisplayFrame::capture(window, Rect::new(0.0, 0.0, 800.0, 480.0)).unwrap().unwrap();
        let _held = window.panes[&pane_id].parser.lock();
        let sample = test.smoke.frozen_recovery_marker_sample(owner, &frame).unwrap();
        if owner == test.windows[2].0 {
            assert!(frame.entries[0].view.payload.recovery_proof.is_none());
            assert!(sample.marks.is_empty());
        } else {
            assert_eq!(
                sample.marks,
                [RecoveryMark { pane: pane_id, marker_rows: 1, visible: true }]
            );
            test.smoke.observe_recovery_frame(owner, 7, &sample, &PresentOutcome::Presented);
        }
    }
    test.probe = test.smoke.recovery_probe.take().unwrap();
    assert_eq!(test.observe(7), Ok(true));
}

// Invalid batches must leave both the first healthy PTY and its display request untouched.
fn assert_rejected(test: &mut Enrollment) {
    let original = test.requests();
    let result = test.send();
    assert_eq!(test.next_tickets(), [1, 1, 1]);
    assert!(result.is_err());
    for (before, after) in original.iter().zip(test.requests()) {
        assert!(Arc::ptr_eq(before, &after));
    }
}

// Empty text would match every row; reject it before the first shell admission.
#[test]
fn recovery_enrollment_empty_marker_rejects_the_whole_batch() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    test.smoke.marker.clear();
    assert_rejected(&mut test);
}

// Stale identity on the last PTY fails the entire send and the live proof check.
#[test]
fn recovery_enrollment_prevalidates_the_last_shell_before_the_first_write() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    assert_ne!(test.probe.panes[1].pid, 0);
    test.probe.panes[1].pid = 0;
    assert_rejected(&mut test);
    let original = test.requests();
    test.probe.stage = Stage::Baseline;
    assert_eq!(test.observe(7), Err(FAILURE));
    for (before, after) in original.iter().zip(test.requests()) {
        assert!(Arc::ptr_eq(before, &after));
    }
}

// Hiding discards demand. A proof tick must wait for ordinary visibility reconciliation
// and then enroll the new request without sending any more bytes to either PTY.
#[test]
fn recovery_enrollment_observe_rearms_only_after_restore() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    test.send().unwrap();
    test.probe.stage = Stage::Baseline;
    let (child, pane_id) = test.windows[1];
    let window = test.app.registry.windows.get_mut(&child).unwrap();
    window.hidden = true;
    window.reconcile_display_views();
    assert!(window.panes[&pane_id].publication.requested_view().is_none());
    assert_eq!(test.observe(7), Ok(false));
    let window = test.app.registry.windows.get_mut(&child).unwrap();
    assert!(window.panes[&pane_id].publication.requested_view().is_none());
    window.hidden = false;
    window.reconcile_display_views();
    let restored = test.requests();
    assert!(restored[1].recovery_marker.is_none());
    assert_eq!(test.observe(7), Ok(false));
    let current = test.requests();
    assert!(current[1].recovery_marker.is_some());
    assert!(!Arc::ptr_eq(&restored[1], &current[1]));
    assert!(Arc::ptr_eq(&restored[0], &current[0]));
    assert!(Arc::ptr_eq(&restored[2], &current[2]));
    assert_eq!(test.observe(7), Ok(false));
    assert!(Arc::ptr_eq(&current[1], &test.requests()[1]));
    assert_eq!(test.next_tickets(), [2, 2, 1]);
}

// Guarded-only windows have live PTYs but no producer demand. Proof must not opt them in.
#[test]
fn recovery_enrollment_guarded_only_panes_keep_display_demand_disabled() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    for proof in &test.probe.panes {
        test.app.registry.pane_mut(proof.pane).unwrap().deactivate_view();
    }
    test.send().unwrap();
    for proof in &test.probe.panes {
        let pane = test.app.registry.pane(proof.pane).unwrap();
        assert!(pane.publication.requested_view().is_none());
    }
    test.probe.stage = Stage::Baseline;
    assert_eq!(test.observe(7), Ok(false));
    assert_eq!(test.next_tickets(), [2, 2, 1]);
    for proof in &test.probe.panes {
        let pane = test.app.registry.pane(proof.pane).unwrap();
        assert!(pane.publication.requested_view().is_none());
        assert!(!pane.publication.has_ready());
    }
}

// Even with presentation credit, every live grid needs strictly more matching rows than
// its own baseline. A busy parser, a rewrite on the same row or a wrong generation must wait.
#[test]
fn recovery_enrollment_live_counts_and_presentations_must_both_be_fresh() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    let [(_, main), (_, child), _] = test.windows;
    write_output(test.app.registry.pane(child).unwrap(), b"proof");
    assert!(test
        .app
        .capture_recovery_marker_baselines(&test.smoke, &mut test.probe.panes)
        .unwrap());
    assert_eq!(test.probe.panes[1].marker_rows, 1);
    test.send().unwrap();
    test.probe.stage = Stage::Baseline;
    for proof in &mut test.probe.panes {
        proof.presented_generation = Some(7);
    }
    write_output(test.app.registry.pane(main).unwrap(), b"proof");
    write_output(test.app.registry.pane(child).unwrap(), b" proof");
    assert_eq!(test.observe(7), Ok(false));
    let pane = test.app.registry.pane(child).unwrap();
    write_output(pane, b"\r\nproof");
    let parser = Arc::clone(&pane.parser);
    let held = parser.lock();
    assert_eq!(test.observe(7), Ok(false));
    drop(held);
    assert_eq!(test.observe(8), Ok(false));
    assert_eq!(test.observe(7), Ok(true));
    test.probe.panes[1].presented_generation = None;
    assert_eq!(test.observe(7), Ok(false));
}

// A missed motion owns its exact ready slot through release. Only marker enrollment waits
// for adoption; the PTY send and the other window's producer must proceed immediately.
#[test]
fn recovery_enrollment_defers_only_staged_thumb_until_next_proof_tick() {
    use sonicterm_cfg::config::ScrollbarMode;

    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    let (owner, pane_id) = test.windows[0];
    let window = test.app.registry.windows.get_mut(&owner).unwrap();
    let pane = &window.panes[&pane_id];
    let original = Arc::clone(pane.display_view().unwrap());
    stage_thumb(window, pane_id);
    assert!(window.end_scrollbar_drag(ScrollbarMode::Auto, Instant::now()));
    window.mouse_down = false;
    let pane = window.panes.get_mut(&pane_id).unwrap();
    let staged = pane.publication.pending_thumb().unwrap();
    assert_eq!(staged.top, Some(40));
    assert!(staged.recovery_marker.is_none());
    assert!(pane.service_local_view());
    test.send().unwrap();
    test.probe.stage = Stage::Baseline;
    assert_eq!(test.next_tickets(), [2, 2, 1]);
    let during_drag = test.requests();
    assert!(Arc::ptr_eq(&staged, &during_drag[0]));
    assert_eq!(test.observe(7), Ok(false));
    let window = test.app.registry.windows.get_mut(&owner).unwrap();
    let pane = &window.panes[&pane_id];
    assert!(Arc::ptr_eq(&staged, &pane.publication.pending_thumb().unwrap()));
    assert!(pane.publication.has_ready());
    assert!(Arc::ptr_eq(&original, pane.display_view().unwrap()));
    assert!(window.adopt_pane_view_at(pane_id, Instant::now()));
    assert_eq!(window.panes[&pane_id].viewport_top_abs, Some(40));
    assert!(Arc::ptr_eq(&staged, &test.requests()[0]));
    assert_eq!(test.observe(7), Ok(false));
    let current = test.requests();
    assert_eq!(current[0].top, Some(40));
    assert!(current[0].recovery_marker.is_some());
    assert!(during_drag[1].recovery_marker.is_some());
    assert!(Arc::ptr_eq(&current[1], &during_drag[1]));
    assert_eq!(test.next_tickets(), [3, 3, 2]);
    assert!(test.smoke.next_probe_at.is_none());
}

// Force the real nonblocking motion path to stage a target while the parser is busy.
fn stage_thumb(window: &mut WindowState, pane_id: u64) {
    use crate::app::scrollbar_input::{ScrollbarDragState, ThumbBinding};
    use sonicterm_cfg::config::ScrollbarMode;
    use sonicterm_ui::scrollbar::{Point, Rect as BarRect, ScrollbarGeometry};

    let parser = Arc::clone(&window.panes[&pane_id].parser);
    let mut held = parser.lock();
    for _ in 0..100 {
        held.grid_mut().scroll_up(1);
    }
    assert_eq!(held.grid().scrollback_len(), 100);
    let viewport_rows = held.grid().rows;
    let drag = ScrollbarDragState {
        pane_id,
        geometry: ScrollbarGeometry {
            track_rect: BarRect::new(190.0, 0.0, 8.0, 120.0),
            thumb_rect: BarRect::new(190.0, 100.0, 8.0, 20.0),
        },
        press_y: 100.0,
        grab_offset: 0.0,
        viewport_rows,
        total_rows: u64::from(viewport_rows) + 100,
    };
    window.mouse_down = true;
    window.begin_scrollbar_drag(drag, ScrollbarMode::Auto, Instant::now());
    window.thumb_binding = ThumbBinding::capture(window, pane_id, held.grid());
    assert!(window.move_thumb(Point::new(191.0, 40.0), ScrollbarMode::Auto));
    drop(held);
}

// The worker may already hold the request when the probe disappears. Warming both live
// slots isolates mark_of's row strings from the fixed cost of publishing another viewport.
#[test]
fn recovery_enrollment_dead_scope_neither_carries_nor_scans_history() {
    if isolated() {
        return;
    }
    let costs = [0, 128].map(|depth| {
        let mut test = Enrollment::new();
        let pane_id = test.windows[0].1;
        let pane = test.app.registry.pane_mut(pane_id).unwrap();
        pane.parser.lock().resize(20, 2);
        pane.display_resized();
        write_output(pane, &b"proof\r\n".repeat(depth + 1));
        assert!(pane.adopt_display_view());
        assert_eq!(pane.display_view().unwrap().payload.grid.scrollback_len(), depth);
        test.send().unwrap();
        let raw = test.requests();
        let scope = test.scope();
        drop(test.probe);
        assert_eq!(scope.strong_count(), 0);
        let pane = test.app.registry.pane_mut(pane_id).unwrap();
        assert!(pane.publication.marker_for(pane.display_key()).is_none());
        let counter = CountAllocations::start();
        assert!(pane.service_local_view());
        let cost = counter.count();
        drop(counter);
        let view = pane.take_ready_view(pane.display_key()).unwrap();
        assert!(Arc::ptr_eq(view.request(), &raw[0]));
        assert!(view.payload.recovery_proof.is_none());
        pane.display_changed();
        pane.request_view(pane.display_key());
        assert!(pane
            .publication
            .requested_view()
            .unwrap()
            .upgrade()
            .unwrap()
            .recovery_marker
            .is_none());
        cost
    });
    assert_eq!(costs[0], costs[1]);
}

// Two expired allocations and unscoped demand are three distinct identities. Comparing
// upgraded Options instead of the raw Weak pointers would reuse a stale ready slot.
#[test]
fn recovery_enrollment_dedup_distinguishes_dead_weak_identities_and_unscoped() {
    let mut pane = marker_pane();
    pane.activate_display();
    let key = pane.display_key();
    pane.request_recovery_marker(key, PROOF_PANE, Some(MARKER));
    let ordinary = pane.publication.requested_view().unwrap().upgrade().unwrap();
    let mut request = (*ordinary).clone();
    for _ in 0..2 {
        let lease = Arc::new(());
        request.recovery_marker.as_mut().unwrap().scope = Some(Arc::downgrade(&lease));
        drop(lease);
        let prior = pane.publication.requested_view().unwrap();
        pane.publication.request_owner_view(request.clone());
        let next = pane.publication.requested_view().unwrap();
        assert!(!prior.ptr_eq(&next));
        assert!(pane.service_local_view());
        pane.publication.request_owner_view(request.clone());
        assert!(next.ptr_eq(&pane.publication.requested_view().unwrap()));
        assert!(pane.publication.has_ready());
    }
    pane.publication.request_owner_view((*ordinary).clone());
    assert!(!pane.publication.has_ready());
    assert!(pane.adopt_display_view());
    assert!(pane.display_view().unwrap().payload.recovery_mark(PROOF_PANE, MARKER).is_some());
}

// Keep the same probe, owner, marker, generation and frame during the callback. Only the
// scope changes; the attempt, retained sample and frozen publication must all lose authority.
#[test]
fn recovery_enrollment_projected_completion_requires_the_same_live_scope() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    let (owner, pane_id) = test.windows[0];
    let pane = test.app.registry.pane_mut(pane_id).unwrap();
    write_output(pane, b"proof");
    pane.request_recovery_marker(pane.display_key(), pane_id, Some(MARKER));
    assert!(pane.adopt_display_view());
    let outer = Rect::new(0.0, 0.0, 800.0, 480.0);
    let unscoped =
        DisplayFrame::capture(&test.app.registry.windows[&owner], outer).unwrap().unwrap();
    test.send().unwrap();
    test.probe.stage = Stage::Baseline;
    let old = test.scope();
    assert!(test.app.registry.pane_mut(pane_id).unwrap().adopt_display_view());
    let mut app = test.install();
    let _device = projected_tests::usable_device(owner, 7);
    let frame = DisplayFrame::capture(&app.registry.windows[&owner], outer).unwrap().unwrap();
    let smoke = app.services.runtime_smoke.as_ref().unwrap();
    assert!(smoke.frozen_recovery_marker_sample(owner, &unscoped).unwrap().marks.is_empty());
    let attempt = app.begin_projected_recovery(owner, &frame).unwrap();
    assert_eq!(
        attempt.sample.marks,
        [RecoveryMark { pane: pane_id, marker_rows: 1, visible: true }]
    );
    let sample = attempt.sample.clone();
    assert_eq!(old.strong_count(), 1);
    let smoke = app.services.runtime_smoke.as_mut().unwrap();
    let probe = smoke.recovery_probe.as_mut().unwrap();
    // A different *live* scope must fail independently of the liveness guard.
    let previous = probe.enrollment.replace(Arc::new(())).unwrap();
    assert!(smoke.frozen_recovery_marker_sample(owner, &frame).unwrap().marks.is_empty());
    drop(previous);
    assert_eq!(old.strong_count(), 0);
    assert!(smoke.frozen_recovery_marker_sample(owner, &frame).unwrap().marks.is_empty());
    assert!(frame.is_current(&app.registry.windows[&owner]));
    app.finish_projected_recovery(Some(attempt), &PresentOutcome::Presented);
    let smoke = app.services.runtime_smoke.as_mut().unwrap();
    smoke.observe_recovery_frame(owner, 7, &sample, &PresentOutcome::Presented);
    assert_eq!(smoke.recovery_probe.as_ref().unwrap().panes[0].presented_generation, None);
    let mut smoke = app.services.runtime_smoke.take().unwrap();
    let mut probe = smoke.recovery_probe.take().unwrap();
    assert!(!app.observe_recovery_markers(&smoke, &mut probe, 7).unwrap());
    smoke.recovery_probe = Some(probe);
    app.services.runtime_smoke = Some(smoke);
    assert!(app.registry.pane_mut(pane_id).unwrap().adopt_display_view());
    let rearmed = DisplayFrame::capture(&app.registry.windows[&owner], outer).unwrap().unwrap();
    let attempt = app.begin_projected_recovery(owner, &rearmed).unwrap();
    app.finish_projected_recovery(Some(attempt), &PresentOutcome::Presented);
    let probe = app.services.runtime_smoke.as_ref().unwrap().recovery_probe.as_ref().unwrap();
    assert_eq!(probe.panes[0].presented_generation, Some(7));
}

// A later independent probe may already own the same text on both panes. Cancelling the
// earlier one must not withdraw the newer producer's demand or its ready credit.
#[test]
fn recovery_enrollment_old_cancellation_preserves_same_text_rearm() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    test.send().unwrap();
    let old = test.scope();
    let mut previous = std::mem::replace(&mut test.probe, RecoveryProbe::new(Instant::now()));
    for proof in &previous.panes {
        let pty = test.app.registry.pane(proof.pane).unwrap().pty.as_ref().unwrap();
        test.probe.panes.push(PaneProof {
            window: proof.window,
            pane: proof.pane,
            pid: proof.pid,
            exit: pty.child_exit_probe(),
            marker_rows: 0,
            presented_generation: None,
        });
    }
    test.send().unwrap();
    let current = test.scope();
    assert!(!old.ptr_eq(&current));
    let requests = test.requests();
    for proof in &test.probe.panes {
        assert!(test.app.registry.pane_mut(proof.pane).unwrap().service_local_view());
    }
    previous.revoke_markers(&mut test.app.registry.windows);
    assert_eq!(old.strong_count(), 0);
    assert_eq!(current.strong_count(), 1);
    for (before, after) in requests.iter().zip(test.requests()) {
        assert!(Arc::ptr_eq(before, &after));
    }
    for proof in &test.probe.panes {
        assert!(test.app.registry.pane(proof.pane).unwrap().publication.has_ready());
    }
}

// Leaving the two proof stages, success, failure and the actual phase deadline all pass
// through the driver's own verdict path. No tick may run at the deadline.
#[test]
fn recovery_enrollment_driver_revokes_on_quiet_terminal_and_deadline() {
    if isolated() {
        return;
    }
    for case in ["quiet", "success", "failure", "deadline"] {
        let mut test = Enrollment::new();
        test.send().unwrap();
        let scope = test.scope();
        test.probe.stage = Stage::Recovering;
        let now = test.probe.started + if case == "deadline" { DEADLINE } else { Duration::ZERO };
        let roles = test.windows;
        let mut app = test.install();
        let terminal = app.advance_gpu_recovery_smoke(now, |_, _, probe| match case {
            "quiet" => {
                probe.stage = Stage::Quiet { until: now + QUIET_INTERVAL };
                Ok(false)
            }
            "success" => Ok(true),
            "failure" => Err(FAILURE),
            _ => panic!("deadline must precede native work"),
        });
        assert_eq!(terminal, case != "quiet");
        assert_eq!(scope.strong_count(), 0, "{case}");
        let smoke = app.services.runtime_smoke.as_ref().unwrap();
        assert_eq!(
            smoke.outcome(),
            match case {
                "quiet" => None,
                "success" => Some(Ok(())),
                _ => Some(Err(FAILURE)),
            }
        );
        assert_eq!(app.gpu_recovery_smoke_deadline().is_some(), !terminal);
        assert_unarmed(&app, roles);
    }
}

fn assert_unarmed(app: &App, roles: [(WindowId, u64); 3]) {
    for (owner, pane_id) in roles {
        let pane = &app.registry.windows[&owner].panes[&pane_id];
        let raw = pane.publication.requested_view().unwrap().upgrade().unwrap();
        assert!(raw.recovery_marker.is_none());
    }
}

// The second real queue rejects a size violation after the first admitted the inert draft.
// Neither the failed round nor the previously active round may keep capture enabled.
#[test]
fn recovery_enrollment_partial_send_withdraws_the_entire_round() {
    if isolated() {
        return;
    }
    let mut test = Enrollment::new();
    test.send().unwrap();
    let scope = test.scope();
    test.probe.stage = Stage::Baseline;
    test.probe.oversized_for = Some(test.windows[1].1);
    assert_eq!(test.send(), Err(FAILURE));
    assert_eq!(test.next_tickets(), [3, 2, 1]);
    assert_eq!(scope.strong_count(), 0);
    assert_unarmed(&test.app, test.windows);
}

// A terminal verdict can also originate outside the native driver. The retained state
// must not keep an already queued worker request armed without access to the windows.
#[test]
fn recovery_enrollment_terminal_state_alone_invalidates_worker_scope() {
    if isolated() {
        return;
    }
    for watchdog in [true, false] {
        let mut test = Enrollment::new();
        test.send().unwrap();
        let scope = test.scope();
        test.probe.stage = Stage::Baseline;
        test.smoke.recovery_probe = Some(test.probe);
        if watchdog {
            test.smoke.fail_from_watchdog(Instant::now());
        } else {
            test.smoke.fail(FAILURE);
        }
        assert_eq!(test.smoke.outcome(), Some(Err(FAILURE)));
        assert_eq!(scope.strong_count(), 0);
        let pane_id = test.windows[0].1;
        let pane = test.app.registry.pane_mut(pane_id).unwrap();
        pane.service_overlay_on_worker(pane_id);
        assert!(pane.adopt_display_view());
        assert!(pane.display_view().unwrap().payload.recovery_proof.is_none());
    }
}

// The real watchdog and installation paths must retire a live proof even when its
// RuntimeSmokeState is still retained for the verdict or superseded by an identical marker.
#[test]
fn recovery_enrollment_watchdog_and_replacement_withdraw_own_requests() {
    if isolated() {
        return;
    }
    for watchdog in [true, false] {
        let mut test = Enrollment::new();
        test.send().unwrap();
        test.probe.stage = Stage::Baseline;
        let roles = test.windows;
        let scope = test.scope();
        let mut app = test.install();
        if watchdog {
            assert!(app.handle_runtime_smoke_timeout());
            assert_eq!(app.runtime_smoke_result(), Err(FAILURE));
        } else {
            let spec = crate::app::RuntimeSmokeSpec::new(
                "idle",
                MARKER,
                b" ".to_vec(),
                "cfg".into(),
                "logs".into(),
            )
            .unwrap();
            app.install_runtime_smoke(&spec, 0, RuntimeSmokeScenario::DeviceRecovery);
        }
        assert_eq!(scope.strong_count(), 0);
        assert_unarmed(&app, roles);
    }
}

// The pending press owns the ready replacement even on cancellation. Revoking the scope
// must silence both a delayed capture and a retained proof without losing the drag target.
#[test]
fn recovery_enrollment_revoke_preserves_active_thumb_before_and_after_freeze() {
    if isolated() {
        return;
    }
    for ready in [false, true] {
        let mut test = Enrollment::new();
        test.send().unwrap();
        test.probe.stage = Stage::Baseline;
        let scope = test.scope();
        let (owner, pane_id) = test.windows[0];
        let window = test.app.registry.windows.get_mut(&owner).unwrap();
        let pane = window.panes.get_mut(&pane_id).unwrap();
        write_output(pane, b"proof");
        assert!(pane.adopt_display_view());
        stage_thumb(window, pane_id);
        let pane = window.panes.get_mut(&pane_id).unwrap();
        let staged = pane.publication.pending_thumb().unwrap();
        assert!(scope.ptr_eq(staged.recovery_marker.as_ref().unwrap().scope.as_ref().unwrap()));
        if ready {
            assert!(pane.service_local_view());
        }
        assert_eq!(test.observe(7), Ok(false));
        test.probe.revoke_markers(&mut test.app.registry.windows);
        assert_eq!(scope.strong_count(), 0);
        assert!(test.requests()[1].recovery_marker.is_none());
        let window = test.app.registry.windows.get_mut(&owner).unwrap();
        let pane = &window.panes[&pane_id];
        assert!(Arc::ptr_eq(&staged, &pane.publication.pending_thumb().unwrap()));
        assert_eq!(pane.publication.has_ready(), ready);
        assert!(window.adopt_pane_view_at(pane_id, Instant::now()));
        assert!(window.thumb_binding.is_some());
        let pane = &window.panes[&pane_id];
        assert_eq!(pane.viewport_top_abs, Some(40));
        let view = pane.display_view().unwrap();
        assert_eq!(view.payload.recovery_proof.is_some(), ready);
        assert!(pane.publication.marker_for(pane.display_key()).is_none());
        let frame =
            DisplayFrame::capture(window, Rect::new(0.0, 0.0, 800.0, 480.0)).unwrap().unwrap();
        test.smoke.recovery_probe = Some(test.probe);
        assert!(test.smoke.frozen_recovery_marker_sample(owner, &frame).unwrap().marks.is_empty());
    }
}
