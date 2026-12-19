//! Presentation proof through the shared bridge with real pane identities and no GPU fault.

use super::*;
use crate::app::{
    frame_counters::{DispatchScope, DispatchTotals},
    mod_tests::{input_test_windows, InputTestApp},
    next_pane_id,
    pty_test_support::isolated,
    redraw::{
        redraw_dispatch_tests::{at_ms, fake_now, set_fake_now, test_base},
        FrameSettlement,
    },
    RuntimeSmokeScenario,
};
use sonicterm_cfg::keymap::Direction;
use sonicterm_gpu::core::{FrameOutcome, SkipReason, SurfaceRetryReason, SuspendedContext};
use sonicterm_gpu::device_errors::DeviceGate;
use sonicterm_render_model::SnapshotSource;
use sonicterm_ui::pane::Rect;
use std::cell::Cell;
use std::sync::atomic::Ordering;

// Only the missing renderer's generation and usability are injected. The production
// publication, smoke probe, marker baseline and presentation verdict remain independent.
thread_local! {
    static DEVICE: Cell<Option<(WindowId, u64, bool)>> = const { Cell::new(None) };
    static READS: Cell<usize> = const { Cell::new(0) };
}

pub(in crate::app::runtime_smoke::gpu_recovery_smoke) fn sample(
    owner: WindowId,
) -> Option<(u64, bool)> {
    READS.set(READS.get() + 1);
    let (window, generation, usable) = DEVICE.get()?;
    (owner == window).then_some((generation, usable))
}

pub(super) struct DeviceScope;

// The enrollment suite exercises the same before/after hooks without a native device.
pub(super) fn usable_device(owner: WindowId, generation: u64) -> DeviceScope {
    assert!(DEVICE.get().is_none());
    DEVICE.set(Some((owner, generation, true)));
    DeviceScope
}

impl Drop for DeviceScope {
    // Lifecycle: discard evidence even when a callback assertion unwinds on the test thread.
    fn drop(&mut self) {
        DEVICE.set(None);
        READS.set(0);
    }
}

// The real idle PTYs supply exit probes but have no VT workers. Put each proof at a
// different layout index and focus its sibling so neither position nor focus can select it.
fn fixture() -> (InputTestApp, [(WindowId, u64); 2]) {
    let (mut app, [main, child, _]) = input_test_windows();
    app.frame_counters = None;
    app.__test_set_dispatch_clock(fake_now);
    set_fake_now(test_base());
    let mut smoke = RuntimeSmokeState::new(42);
    smoke.marker = MARKER.to_owned();
    smoke.scenario = RuntimeSmokeScenario::DeviceRecovery;
    smoke.phase = RuntimeSmokePhase::RecoveryReady;
    let mut probe = RecoveryProbe::new(fake_now());
    probe.original_generation = 7;
    probe.child = Some(child.0);
    probe.stage = Stage::Recovering;
    for ((owner, pane_id), side) in [(main, Direction::Right), (child, Direction::Left)] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert!(window.renderer.is_none() && window.window.is_none());
        window.redraw.frame_counters = None;
        let sibling = next_pane_id();
        assert!(window.tab_states[0].tree.split(pane_id, side, sibling));
        window.tab_states[0].active_pane = sibling;
        window.panes.attach_new(sibling, marker_pane());
        window.reconcile_display_views();
        for id in [pane_id, sibling] {
            let pane = window.panes.get_mut(&id).unwrap();
            pane.parser.lock().resize(20, 2);
            pane.display_resized();
            write_output(pane, b"proof");
            pane.request_recovery_marker(pane.display_key(), id, Some(MARKER));
            assert!(pane.adopt_display_view());
        }
        let pane = &window.panes[&pane_id];
        let baseline = pane.display_view().unwrap().payload.recovery_mark(pane_id, MARKER).unwrap();
        assert_eq!(baseline.marker_rows, 1);
        let pty = pane.pty.as_ref().unwrap();
        probe.panes.push(PaneProof {
            window: owner,
            pane: pane_id,
            pid: pty.pid().unwrap(),
            exit: pty.child_exit_probe(),
            marker_rows: baseline.marker_rows,
            presented_generation: None,
        });
    }
    smoke.recovery_probe = Some(probe);
    app.services.runtime_smoke = Some(smoke);
    (app, [main, child])
}

fn credits(app: &App) -> [Option<u64>; 2] {
    let smoke = app.services.runtime_smoke.as_ref().unwrap();
    let probe = smoke.recovery_probe.as_ref().unwrap();
    [probe.panes[0].presented_generation, probe.panes[1].presented_generation]
}

// Publish fresh evidence independently for each attempt. A newer, contradictory live grid
// stays unadopted unless the callback explicitly accepts the same-key replacement.
fn projection(app: &mut App, owner: WindowId, proof: u64, case: &str) -> DisplayFrame {
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let sibling = window.tab_states[0].active_pane;
    assert_ne!(proof, sibling);
    for id in [proof, sibling] {
        let pane = window.panes.get_mut(&id).unwrap();
        let marker = if id == proof && case == "unenrolled" { None } else { Some(MARKER) };
        if id == proof && case == "misbound" {
            // Withdraw the prior enrollment before giving this pane the sibling's marker ID.
            pane.request_recovery_marker(pane.display_key(), proof, None);
            pane.request_recovery_marker(pane.display_key(), sibling, marker);
        } else {
            pane.request_recovery_marker(pane.display_key(), id, marker);
        }
        write_output(pane, b"\x1b[2J\x1b[3J\x1b[H");
        let text: &[u8] = match (id == proof, case) {
            (true, "hidden marker") => b"proof\r\nproof\r\nnext\r\nlast",
            (true, "old marker") => b"proof",
            (true, "sibling only") => b"other",
            _ => b"proof\r\nnext\r\nproof",
        };
        write_output(pane, text);
        assert!(pane.adopt_display_view());
    }
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 800.0, 480.0)).unwrap().unwrap();
    assert_eq!(frame.entries.len(), 2);
    let entry = &frame.entries[1 - frame.active_pos];
    assert_eq!(entry.id, proof);
    let mark = entry.view.payload.recovery_mark(proof, MARKER);
    let expected = match case {
        "hidden marker" => Some((2, false)),
        "old marker" => Some((1, true)),
        "sibling only" => Some((0, false)),
        "unenrolled" => None,
        "misbound" => {
            assert!(entry.view.payload.recovery_mark(sibling, MARKER).is_some());
            None
        }
        _ => Some((2, true)),
    };
    assert_eq!(mark.map(|mark| (mark.marker_rows, mark.visible)), expected);
    let active = &frame.entries[frame.active_pos];
    let decoy = active.view.payload.recovery_mark(sibling, MARKER).unwrap();
    assert!(mark_proves(&decoy, 1));
    let pane = window.panes.get_mut(&proof).unwrap();
    write_output(pane, b"\x1b[2J\x1b[3J\x1b[Hother");
    if expected != Some((2, true)) {
        write_output(pane, b"\r\nproof\r\nproof");
    }
    if case == "superseded" {
        // Prepare a same-key replacement now so taking it during render needs no live probe.
        assert!(pane.service_local_view());
    }
    assert!(frame.is_current(window));
    frame
}

fn draw(app: &mut App, target: (WindowId, u64), case: &str, outcome: PresentOutcome) {
    let (owner, proof) = target;
    let main = app.registry.main_window_id.unwrap();
    let probe = app.services.runtime_smoke.as_ref().unwrap().recovery_probe.as_ref().unwrap();
    let peer = if owner == main { probe.child.unwrap() } else { main };
    app.__test_set_frontmost_window(Some(peer));
    set_fake_now(at_ms(fake_now(), 100));
    let frame = projection(app, owner, proof, case);
    let entry = &frame.entries[1 - frame.active_pos];
    let active = &frame.entries[frame.active_pos];
    let sibling = active.id;
    let window = &app.registry.windows[&owner];
    let parsers = [proof, sibling].map(|id| Arc::clone(&window.panes[&id].parser));
    let images = [proof, sibling].map(|id| Arc::clone(&window.panes[&id].inline_images));
    let smoke = app.services.runtime_smoke.as_ref().unwrap();
    let stage = smoke.recovery_probe.as_ref().unwrap().stage;
    let generation = match case {
        "old device" => 7,
        "replacement at baseline" => 8,
        _ if stage == Stage::Baseline => 7,
        _ => 8,
    };
    let prior = credits(app);
    let deadline = smoke.next_probe_at;
    // A probe installed during the callback cannot claim a draw it never enrolled.
    let mut late = (case == "late smoke").then(|| app.services.runtime_smoke.take().unwrap());
    let mut late_probe = (case == "late probe")
        .then(|| app.services.runtime_smoke.as_mut().unwrap().recovery_probe.take().unwrap());
    let _device = DeviceScope;
    assert!(DEVICE.get().is_none());
    let observed = if case == "foreign device" { peer } else { owner };
    DEVICE.set((case != "missing before").then_some((observed, generation, case != "lost before")));
    assert!(sample(if observed == peer { owner } else { peer }).is_none());
    READS.set(0);
    assert!(app.frame_counters_snapshot().is_none());
    assert!(app.admit_published_redraw(owner, sibling, active.view.key()));
    // Lock order: both parsers in pane ID order before either image store. Isolation bounds
    // regressions which try to read a live marker or reacquire media during presentation.
    assert!(proof < sibling);
    let live = parsers.each_ref().map(|parser| parser.lock());
    // Establish the contrary live verdict before the draw. Only frozen rows may be read in it.
    let newer = mark_of(proof, live[0].grid(), None, MARKER);
    assert_eq!(
        mark_proves(&newer, 1),
        matches!(case, "hidden marker" | "old marker" | "sibling only" | "unenrolled" | "misbound")
    );
    let totals = Arc::new(DispatchTotals::default());
    let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
    let settlement = FrameSettlement::of(&outcome);
    let result = app
        .present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                let media = images.each_ref().map(|store| store.try_lock().unwrap());
                assert_eq!(source.active, sibling);
                if let Some(smoke) = late.take() {
                    assert!(app.services.runtime_smoke.replace(smoke).is_none());
                }
                if let Some(probe) = late_probe.take() {
                    let smoke = app.services.runtime_smoke.as_mut().unwrap();
                    assert!(smoke.recovery_probe.replace(probe).is_none());
                }
                assert_eq!(credits(app), prior, "a callback cannot credit itself");
                assert!(media.iter().all(|store| store.is_empty()));
                assert!(source.panes[1 - frame.active_pos].belongs_to(entry));
                source.lend(|panes| {
                    assert_eq!(panes.len(), 2);
                    let drawn = &panes[1 - frame.active_pos];
                    assert!(!drawn.is_active && drawn.id == proof);
                    assert_eq!(drawn.grid.identity(), entry.view.payload.grid.identity());
                });
                match case {
                    "lost after" => DEVICE.set(Some((owner, generation, false))),
                    "missing after" => DEVICE.set(None),
                    "missing before" | "lost before" => DEVICE.set(Some((owner, generation, true))),
                    "swapped" => DEVICE.set(Some((owner, generation + 1, true))),
                    "stale sibling" => {
                        app.registry.windows[&owner].panes[&sibling].display_changed()
                    }
                    "superseded" => {
                        let pane = app.registry.pane_mut(proof).unwrap();
                        let replacement = pane.take_ready_view(entry.view.key()).unwrap();
                        pane.install_display_view(&replacement);
                        assert_eq!(pane.display_key(), entry.view.key());
                        assert!(!Arc::ptr_eq(&replacement, &entry.view));
                    }
                    "hidden window" => app.registry.windows.get_mut(&owner).unwrap().hidden = true,
                    "finished" => app.services.runtime_smoke.as_mut().unwrap().fail(FAILURE),
                    "changed marker" => {
                        app.services.runtime_smoke.as_mut().unwrap().marker = "other".into()
                    }
                    _ => {}
                }
                assert_eq!(
                    frame.is_current(&app.registry.windows[&owner]),
                    !matches!(case, "stale sibling" | "superseded")
                );
                FrameOutcome { outcome, receipts: Vec::new() }
            },
            |_, _| panic!("no receipt to clear"),
        )
        .unwrap()
        .expect("admitted recovery frame");
    drop(scope);
    drop(live);
    assert_eq!(FrameSettlement::of(&result), settlement);
    assert_eq!((totals.locks.load(Ordering::Relaxed), totals.wait.snapshot().count()), (0, 0));
    assert!(READS.get() <= 2, "do not poll the device for proof");
    if matches!(case, "late smoke" | "late probe" | "inactive") {
        assert_eq!(READS.get(), 0, "no active recovery smoke at admission");
    }
    assert_eq!(app.services.runtime_smoke.as_ref().unwrap().next_probe_at, deadline);
    assert!(app.frame_counters_snapshot().is_none());
}

/// Baseline and replacement each require both windows' own unfocused proof panes. A live
/// clear after capture cannot revoke a fresh marker in the frame that actually presented.
#[test]
fn projected_recovery_credits_only_the_drawn_owner_without_counters() {
    if isolated() {
        return;
    }
    let (mut app, windows) = fixture();
    let observed = [Stage::Baseline, Stage::Recovering].map(|stage| {
        let probe = app.services.runtime_smoke.as_mut().unwrap().recovery_probe.as_mut().unwrap();
        probe.stage = stage;
        for proof in &mut probe.panes {
            proof.presented_generation = None;
        }
        windows.map(|target| {
            draw(&mut app, target, "fresh", PresentOutcome::Presented);
            credits(&app)
        })
    });
    assert_eq!(
        observed,
        [[[Some(7), None], [Some(7), Some(7)]], [[Some(8), None], [Some(8), Some(8)]],]
    );
}

/// A fresh sibling or newer live output cannot supply missing, old, hidden or misbound
/// proof. A different marker or a terminal smoke state cannot inherit an earlier draw.
#[test]
fn projected_recovery_rejects_hidden_stale_and_misbound_markers() {
    if isolated() {
        return;
    }
    let (mut app, windows) = fixture();
    for [target, peer] in [windows, [windows[1], windows[0]]] {
        for case in [
            "hidden marker",
            "old marker",
            "sibling only",
            "unenrolled",
            "wrong marker",
            "changed marker",
            "foreign proof",
            "inactive",
            "late smoke",
            "late probe",
            "finished",
            "hidden window",
            "stale sibling",
            "superseded",
            "misbound",
        ] {
            let smoke = app.services.runtime_smoke.as_mut().unwrap();
            smoke.marker = if case == "wrong marker" { "other" } else { MARKER }.into();
            smoke.phase = RuntimeSmokePhase::RecoveryReady;
            smoke.outcome = None;
            smoke.scenario = if case == "inactive" {
                RuntimeSmokeScenario::Default
            } else {
                RuntimeSmokeScenario::DeviceRecovery
            };
            let probe = smoke.recovery_probe.as_mut().unwrap();
            let enrolled = probe.panes.iter_mut().find(|proof| proof.pane == target.1).unwrap();
            enrolled.window = if case == "foreign proof" { peer.0 } else { target.0 };
            draw(&mut app, target, case, PresentOutcome::Presented);
            assert_eq!(credits(&app), [None, None], "{case}");
            app.registry.windows.get_mut(&target.0).unwrap().hidden = false;
            if case == "stale sibling" {
                let sibling = app.__test_child_active_pane(target.0).unwrap();
                assert!(app.registry.pane_mut(sibling).unwrap().adopt_display_view());
            }
        }
    }
}

/// The same usable device must bracket the draw; neither old-generation pixels nor a
/// different renderer's observation can establish presentation for the recovery phase.
#[test]
fn projected_recovery_rejects_wrong_stage_and_device_changes() {
    if isolated() {
        return;
    }
    let (mut app, windows) = fixture();
    for target in windows {
        for case in [
            "old device",
            "replacement at baseline",
            "lost before",
            "lost after",
            "missing before",
            "missing after",
            "swapped",
            "foreign device",
            "capture",
        ] {
            let stage = match case {
                "replacement at baseline" => Stage::Baseline,
                "capture" => Stage::Capture,
                _ => Stage::Recovering,
            };
            app.services.runtime_smoke.as_mut().unwrap().recovery_probe.as_mut().unwrap().stage =
                stage;
            draw(&mut app, target, case, PresentOutcome::Presented);
            assert_eq!(credits(&app), [None, None], "{case}");
        }
    }
}

/// A valid proof and usable device cannot turn retries, cached pixels, skips or failures
/// into a presentation. Run the stopped outcome last because it parks the owner.
#[test]
fn projected_recovery_rejects_nonpresentations() {
    if isolated() {
        return;
    }
    let (mut app, windows) = fixture();
    for target in windows {
        for outcome in [
            PresentOutcome::CachedReblit,
            PresentOutcome::Skipped(SkipReason::Unchanged),
            PresentOutcome::AtlasRetry,
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout),
            PresentOutcome::Failed(anyhow::anyhow!("presentation failed")),
            PresentOutcome::RenderingUnavailable(SuspendedContext {
                generation: 8,
                gate: DeviceGate { state: DeviceState::Lost, destroy_requested: false },
                reports_stop: true,
            }),
        ] {
            draw(&mut app, target, "fresh", outcome);
            assert_eq!(credits(&app), [None, None]);
        }
    }
}
