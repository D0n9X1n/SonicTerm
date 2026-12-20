use super::*;
use crate::app::{
    media::InlineMediaPool,
    pane_publication::{PaneView, PublishedView, ViewRequest},
    spawn_pane::publish_grid_change,
    visible_frame::DisplayFrame,
    PaneState,
};
use crate::lib_tests::CountAllocations;
use parking_lot::Mutex;
use sonicterm_gpu::recovery::RecoveryCounts;
use sonicterm_grid::grid::Grid;
use sonicterm_vt::vt::{CaptureStagingPool, Parser};

fn snapshot() -> RecoverySnapshot {
    RecoverySnapshot {
        committed: 2,
        phase: RecoveryPhase::Active,
        attempts_used: 1,
        worker_busy: false,
        counts: RecoveryCounts { rebuilds: 1, requests: 1, ..RecoveryCounts::default() },
    }
}

/// A replacement is credited only after one committed request on a genuinely new generation.
#[test]
fn exactly_one_new_active_generation_satisfies_recovery() {
    let good = snapshot();
    assert!(one_rebuild(good, 1));
    assert!(!one_rebuild(good, 2));
    assert!(!one_rebuild(RecoverySnapshot { phase: RecoveryPhase::Exhausted, ..good }, 1));
    for counts in [
        RecoveryCounts { requests: 0, ..good.counts },
        RecoveryCounts { requests: 2, ..good.counts },
        RecoveryCounts { rebuilds: 0, ..good.counts },
        RecoveryCounts { rebuilds: 2, ..good.counts },
        RecoveryCounts { failed_attempts: 1, ..good.counts },
    ] {
        assert!(!one_rebuild(RecoverySnapshot { counts, ..good }, 1));
    }
}

/// A fresh probe owns no native window or shell before production window creation establishes identities.
#[test]
fn recovery_probe_starts_without_native_custody() {
    let now = Instant::now();
    let probe = RecoveryProbe::new(now);
    assert_eq!(probe.started, now);
    assert_eq!(probe.stage, Stage::Create);
    assert!(probe.child.is_none());
    assert!(probe.panes.is_empty());
    assert!(probe.original_state.is_none());
    assert_eq!(DEADLINE, Duration::from_secs(24));
    assert!(QUIET_INTERVAL < DEADLINE);
    assert_eq!(probe.recovered_generation, None);
    assert!(!probe.stale_event_observed);
}

/// The recovery-marker scan over one checkout of the two adapters and the probe, read as LF.
fn check_recovery_marker_proof(main: &str, child: &str, probe: &str) {
    for source in [main.replace("\r\n", "\n"), child.replace("\r\n", "\n")] {
        let draw = source.find("self.draw_projected(").unwrap();
        assert!(draw < source.find("outcome.into_render_result()").unwrap());
        assert!(!source.contains("panes_slice"));
        let bridge = include_str!("visible_frame.rs");
        let sample = bridge.find("self.begin_projected_recovery(").unwrap();
        let render = bridge.find("render(self, source)").unwrap();
        let evidence = bridge.find("self.finish_projected_recovery(recovery, &outcome)").unwrap();
        assert!(sample < render && render < evidence);
        assert!(probe.contains(
            "smoke.observe_recovery_frame(owner, attempt.generation, &attempt.sample, outcome)"
        ));
    }
    let source = probe.replace("\r\n", "\n");
    let observe = source.split_once("pub(super) fn observe_frame(").unwrap().1;
    let observe = observe.split_once("impl App").unwrap().0;
    assert!(observe.contains("PresentOutcome::Presented"));
    assert!(observe.contains("proof.window == window"));
    assert!(observe.contains("mark.pane == proof.pane"));
    assert!(observe.contains("mark_proves(mark, proof.marker_rows)"));
    // Only the producer reads the live grid. The bridge consumes that publication's evidence.
    assert!(source.contains("entry.view.payload.recovery_mark(entry.id, self.marker())"));
    assert!(source.contains("smoke.frozen_recovery_marker_sample(owner, frame)"));
    assert!(include_str!("spawn_pane_snapshot.rs").contains("mark_of("));
    let mark = source.split_once("pub(in crate::app) fn mark_of(").unwrap().1;
    let mark = mark.split_once("\n}\n").unwrap().0;
    assert!(mark.contains("grid_marker_rows(grid, marker)"));
    assert!(mark.contains("visible_marker(grid, viewport_top_abs, marker)"));
    assert!(!observe.split_once("pub(super) fn observe_device_event").unwrap().0.contains("grid"));
    assert!(observe
        .contains("accepts_proof_generation(self.stage, self.original_generation, generation)"));
    assert!(observe.contains("proof.presented_generation = Some(generation)"));
}

/// The native oracle must consume the same marker-bearing plan before compatibility conversion discards the typed outcome.
#[test]
fn recovery_marker_proof_is_bound_to_each_present_callback() {
    // The marker facts belong to the publication fed to the renderer, and the
    // verdict is applied with the call's outcome before compatibility conversion. Windows CI checks
    // sources out with CRLF line ends, so the scan runs on a CRLF copy too.
    scan_marker_proof_in_both_line_ends([
        concat!(
            include_str!("window_event.rs"),
            "\n",
            include_str!("window_event_pointer.rs"),
            "\n",
            include_str!("window_event_redraw.rs")
        ),
        include_str!("child_window_redraw.rs"),
        include_str!("gpu_recovery_smoke.rs"),
    ]);
}

/// Run the marker-proof scan over the checkout as given and over its CRLF form, built from the
/// LF-normalized text so an already-CRLF checkout never becomes `\r\r\n`.
fn scan_marker_proof_in_both_line_ends(sources: [&str; 3]) {
    check_recovery_marker_proof(sources[0], sources[1], sources[2]);
    let crlf = sources.map(|text| text.replace("\r\n", "\n").replace('\n', "\r\n"));
    check_recovery_marker_proof(&crlf[0], &crlf[1], &crlf[2]);
}

/// A Windows checkout hands include_str! CRLF text; the scan must still read it as LF.
#[test]
fn marker_proof_scan_accepts_a_checkout_that_is_already_crlf() {
    // Building the CRLF variant from CRLF text would yield `\r\r\n`, which one normalization
    // leaves as `\r\n`, so every LF delimiter lookup in the scan would miss.
    let crlf = [
        concat!(
            include_str!("window_event.rs"),
            "\n",
            include_str!("window_event_pointer.rs"),
            "\n",
            include_str!("window_event_redraw.rs")
        ),
        include_str!("child_window_redraw.rs"),
        include_str!("gpu_recovery_smoke.rs"),
    ]
    .map(|text| text.replace("\r\n", "\n").replace('\n', "\r\n"));
    scan_marker_proof_in_both_line_ends([&crlf[0], &crlf[1], &crlf[2]]);
}

/// A pre-loss present never proves recovery, and post-loss observations are accepted only in the recovery stage.
#[test]
fn marker_generation_must_match_the_active_proof_stage() {
    let now = Instant::now();
    assert!(accepts_proof_generation(Stage::Baseline, 7, 7));
    assert!(!accepts_proof_generation(Stage::Baseline, 7, 8));
    assert!(!accepts_proof_generation(Stage::Recovering, 7, 7));
    assert!(accepts_proof_generation(Stage::Recovering, 7, 8));
    for stage in [Stage::Create, Stage::Capture, Stage::Quiet { until: now }, Stage::Release] {
        assert!(!accepts_proof_generation(stage, 7, 7));
        assert!(!accepts_proof_generation(stage, 7, 8));
    }
}

/// A marker retained only in history is not evidence that the current viewport displayed it.
#[test]
fn visible_marker_rejects_hidden_scrollback_and_obeys_the_viewport() {
    let mut parser = sonicterm_vt::vt::Parser::new(sonicterm_grid::grid::Grid::new(20, 2));
    parser.advance(b"marker\r\nnext\r\nlast");
    let grid = parser.grid();
    assert_eq!(grid_marker_rows(grid, "marker"), 1);
    assert!(grid.scrollback_len() > 0);
    assert!(!visible_marker(grid, None, "marker"));
    assert!(visible_marker(grid, Some(0), "marker"));
    assert!(!visible_marker(grid, Some(u64::MAX), "marker"));
    assert!(visible_marker(grid, None, "last"));
}

/// The stale-event oracle waits for event-loop delivery and excludes callbacks observed before its quiet interval.
#[test]
fn stale_device_event_must_arrive_during_the_quiet_stage() {
    let now = Instant::now();
    let mut probe = RecoveryProbe::new(now);
    probe.original_generation = 7;
    probe.observe_device_event(7);
    assert!(!probe.stale_event_observed);
    probe.stage = Stage::Quiet { until: now + QUIET_INTERVAL };
    probe.observe_device_event(8);
    assert!(!probe.stale_event_observed);
    probe.observe_device_event(7);
    assert!(probe.stale_event_observed);
}

/// Teardown still enforces the committed generation and request count, not merely a shrinking renderer total.
#[test]
fn recovery_release_rechecks_identity_and_uses_production_pool_shrink() {
    let source = include_str!("gpu_recovery_smoke.rs");
    let release = source.split_once("            Stage::Release => {").unwrap().1;
    let release = release.split_once("        Ok(false)").unwrap().0;
    assert!(release.contains("one_rebuild(snapshot, probe.original_generation)"));
    assert!(release.contains("probe.recovered_generation != Some(snapshot.committed)"));
    assert!(release.contains("!probe.stale_event_observed"));
    assert!(release.contains("renderer.device_generation() != snapshot.committed"));
    assert!(source.contains("self.warm_window_pool_maintain(event_loop)"));
    assert!(!source.contains("self.registry.warm_window_pool.clear()"));
    let event = concat!(include_str!("event_loop.rs"), "\n", include_str!("event_loop_wait.rs"));
    let tagged =
        event.split_once("UserEvent::GpuDeviceGenerationChanged { generation } => {").unwrap().1;
    let tagged = tagged.split_once("UserEvent::GpuRecoveryReady").unwrap().0;
    assert!(
        tagged.find("self.gpu_generation_changed").unwrap()
            < tagged.find("smoke.observe_recovery_device_event").unwrap()
    );
}

/// A slow startup can leave less than 24 seconds; the earlier watchdog must still log the active phase and its elapsed time.
#[test]
fn process_watchdog_reports_the_probe_stage_before_its_own_deadline() {
    let now = Instant::now();
    let mut state = RuntimeSmokeState::new(20);
    state.scenario = super::super::RuntimeSmokeScenario::DeviceRecovery;
    state.phase = RuntimeSmokePhase::RecoveryReady;
    let mut probe = RecoveryProbe::new(now);
    probe.stage = Stage::Recovering;
    state.recovery_probe = Some(probe);
    let log = super::super::runtime_smoke_tests::capture_timeout(|| {
        state.fail_from_watchdog(now + Duration::from_secs(3));
    });
    assert_eq!(state.outcome(), Some(Err(FAILURE)));
    assert!(log.contains("cause=\"watchdog\""));
    assert!(log.contains("stage=Recovering"));
    assert!(log.contains("elapsed_ms=3000"));
}

/// Production recovery runs before smoke observation, while its dedicated timer is included in the event-loop deadline.
#[test]
fn native_recovery_smoke_runs_after_the_production_recovery_service() {
    let source = concat!(include_str!("event_loop.rs"), "\n", include_str!("event_loop_wait.rs"));
    let wait = source.split_once("pub(in crate::app) fn do_about_to_wait(").unwrap().1;
    let production = wait.find("self.service_gpu_recovery(event_loop, Instant::now())").unwrap();
    let warm = wait.find("self.warm_window_pool_maintain(event_loop)").unwrap();
    let smoke = wait.find("self.drive_gpu_recovery_smoke(event_loop, Instant::now())").unwrap();
    assert!(production < warm && warm < smoke);
    assert!(wait.contains("self.gpu_recovery_smoke_deadline()"));
}

/// Marker facts copied from an unchanged grid agree with reading the grid directly, and the verdict
/// is the drawn frame's: after the grid is rewritten its own facts no longer prove the marker, while
/// the facts copied for the drawn frame still do.
#[test]
fn a_marker_sample_agrees_with_the_grid_and_keeps_the_drawn_frames_verdict() {
    let mut parser = sonicterm_vt::vt::Parser::new(sonicterm_grid::grid::Grid::new(20, 3));
    drop(parser.advance(b"marker one"));
    let drawn = mark_of(7, parser.grid(), None, "marker");
    let read = RecoveryMark {
        pane: 7,
        marker_rows: grid_marker_rows(parser.grid(), "marker"),
        visible: visible_marker(parser.grid(), None, "marker"),
    };
    assert_eq!(drawn, read);
    assert!(mark_proves(&drawn, 0));
    drop(parser.advance(b"\x1b[2J\x1b[3J\x1b[H"));
    assert!(!mark_proves(&mark_of(7, parser.grid(), None, "marker"), 0), "the rewrite hides it");
    assert!(mark_proves(&drawn, 0), "the drawn frame's verdict stands");
}

#[cfg(all(test, any(unix, windows)))]
#[path = "gpu_recovery_smoke_tests_projected_tests.rs"]
pub mod projected_tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "gpu_recovery_smoke_tests_enrollment_tests.rs"]
mod enrollment_tests;

const PROOF_PANE: u64 = 7;
const MARKER: &str = "proof";

// Two rows let one CRLF move a marker outside the frozen viewport without evicting it.
fn marker_pane() -> PaneState {
    let parser = Parser::new_with_staging_pool(Grid::new(20, 2), None, CaptureStagingPool::new());
    PaneState::new_with_media_pool(Arc::new(Mutex::new(parser)), None, &InlineMediaPool::new())
}

fn write_output(pane: &PaneState, bytes: &[u8]) {
    drop(pane.parser.lock().advance(bytes));
    publish_grid_change(&pane.output_generation, &pane.change_signal);
}

// Exercise the real local producer and acceptance slot. Only explicit smoke requests carry
// a marker; ordinary demand must go through the same staging path as a normal pane.
fn publish_marker(pane: &mut PaneState, marker: Option<&str>) -> Arc<PublishedView<PaneView>> {
    let key = pane.display_key();
    if let Some(marker) = marker {
        pane.publication.request_viewport(ViewRequest {
            key,
            force_refit: false,
            top: pane.viewport_top_abs,
            anchor: pane.viewport_anchor,
            overlay: None,
            recovery_marker: Some(RecoveryMarker {
                pane: PROOF_PANE,
                text: Arc::from(marker),
                scope: None,
            }),
        });
    } else {
        pane.request_view(key);
    }
    assert!(pane.service_local_view());
    pane.take_ready_view(key).unwrap()
}

// A hidden row contributes to the baseline even though GridView has no slot for it.
// Repinning reveals that row at the same generation, but does not produce a fresh marker.
#[test]
fn frozen_recovery_mark_counts_hidden_history_and_obeys_the_pin() {
    let mut pane = marker_pane();
    write_output(&pane, b"old\r\nproof proof\r\nnext\r\nlast");
    let tail = publish_marker(&mut pane, Some(MARKER));
    assert_eq!(tail.payload.grid.view_top_abs(), 2);
    assert!(tail.payload.grid.row_at_abs(1).is_none());
    let hidden = tail.payload.recovery_mark(PROOF_PANE, MARKER).unwrap();
    assert_eq!(hidden, mark_of(PROOF_PANE, pane.parser.lock().grid(), None, MARKER));
    assert_eq!((hidden.marker_rows, hidden.visible), (1, false));
    assert!(!mark_proves(&hidden, 0));

    pane.pin_viewport_top(Some(1));
    let pinned = publish_marker(&mut pane, Some(MARKER));
    assert_eq!(pinned.output_generation, tail.output_generation);
    assert_eq!(pinned.payload.grid.view_top_abs(), 1);
    let revealed = pinned.payload.recovery_mark(PROOF_PANE, MARKER).unwrap();
    assert_eq!(revealed, mark_of(PROOF_PANE, pane.parser.lock().grid(), Some(1), MARKER));
    assert_eq!((revealed.marker_rows, revealed.visible), (1, true));
    assert!(!mark_proves(&revealed, hidden.marker_rows));

    // Eviction moves the pin to zero. Using the requested top instead of the resolved
    // projection would miss the surviving marker on the first retained row.
    pane.parser.lock().grid_mut().set_scrollback_limit(1);
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.service_local_view());
    let rebased = pane.take_ready_view(pinned.key()).unwrap();
    assert_eq!(rebased.payload.viewport_top_abs, Some(0));
    assert_eq!(rebased.payload.grid.view_top_abs(), 0);
    assert_eq!(rebased.payload.recovery_mark(PROOF_PANE, MARKER), Some(revealed));
    assert_eq!(tail.payload.recovery_mark(PROOF_PANE, MARKER), Some(hidden));
}

// A later live marker cannot qualify an older view. Conversely a clear cannot erase the
// captured proof. Read both snapshots for the first time with the rewritten parser locked.
#[test]
fn frozen_recovery_mark_survives_clear_and_cannot_borrow_new_output() {
    let mut pane = marker_pane();
    write_output(&pane, b"proof\r\nnext\r\nlast");
    let before = publish_marker(&mut pane, Some(MARKER));
    let baseline = mark_of(PROOF_PANE, pane.parser.lock().grid(), None, MARKER);
    write_output(&pane, b"\r\nproof");
    let drawn = publish_marker(&mut pane, Some(MARKER));
    assert!(drawn.output_generation > before.output_generation);
    let expected = mark_of(PROOF_PANE, pane.parser.lock().grid(), None, MARKER);
    assert_eq!((expected.marker_rows, expected.visible), (2, true));
    write_output(&pane, b"\x1b[2J\x1b[3J\x1b[Hother");
    let cleared = publish_marker(&mut pane, Some(MARKER));
    write_output(&pane, b"\r\nproof");
    let parser = pane.parser.lock();
    let live = mark_of(PROOF_PANE, parser.grid(), None, MARKER);
    assert_eq!((live.marker_rows, live.visible), (1, true));
    assert_eq!(before.payload.recovery_mark(PROOF_PANE, MARKER), Some(baseline));
    let proof = drawn.payload.recovery_mark(PROOF_PANE, MARKER).unwrap();
    assert_eq!(proof, expected);
    assert!(mark_proves(&proof, baseline.marker_rows));
    assert!(!mark_proves(&proof, proof.marker_rows));
    let absent = cleared.payload.recovery_mark(PROOF_PANE, MARKER).unwrap();
    assert_eq!((absent.marker_rows, absent.visible), (0, false));
    assert!(!mark_proves(&absent, 0));
}

// Identical pixels contain both strings. Changing only the requested marker must replace
// demand without authorizing a different marker, a substring or a different proof pane.
#[test]
fn frozen_recovery_mark_is_bound_to_the_requested_marker_and_pane() {
    let mut pane = marker_pane();
    write_output(&pane, b"proof other");
    let first = publish_marker(&mut pane, Some(MARKER));
    let second = publish_marker(&mut pane, Some("other"));
    assert_eq!(first.output_generation, second.output_generation);
    assert!(second.serial > first.serial);
    for (view, wanted, wrong) in [(&first, MARKER, "other"), (&second, "other", MARKER)] {
        let proof = view.payload.recovery_mark(PROOF_PANE, wanted).unwrap();
        assert_eq!(proof, RecoveryMark { pane: PROOF_PANE, marker_rows: 1, visible: true });
        assert!(view.payload.recovery_mark(PROOF_PANE, wrong).is_none());
        assert!(view.payload.recovery_mark(PROOF_PANE, &wanted[..3]).is_none());
        assert!(view.payload.recovery_mark(PROOF_PANE + 1, wanted).is_none());
    }
    let ordinary = publish_marker(&mut pane, None);
    assert_eq!(ordinary.output_generation, second.output_generation);
    assert!(ordinary.request().recovery_marker.is_none());
    assert!(ordinary.payload.recovery_mark(PROOF_PANE, "other").is_none());
}

// mark_of builds a string per row. Warm the same two live slots before counting so history
// depth, not row promotion or mailbox setup, is the only variable in ordinary captures.
#[test]
fn ordinary_publications_skip_recovery_history_scans() {
    let costs = [0, 128].map(|depth| {
        let mut pane = marker_pane();
        write_output(&pane, &b"proof\r\n".repeat(depth + 1));
        let warm = publish_marker(&mut pane, None);
        assert!(warm.request().recovery_marker.is_none());
        assert!(warm.payload.recovery_mark(PROOF_PANE, MARKER).is_none());
        assert_eq!(warm.payload.grid.scrollback_len(), depth);
        pane.display_changed();
        pane.request_view(pane.display_key());
        let counter = CountAllocations::start();
        assert!(pane.service_local_view());
        let allocations = counter.count();
        drop(counter);
        let ordinary = pane.take_ready_view(pane.display_key()).unwrap();
        assert!(ordinary.payload.recovery_mark(PROOF_PANE, MARKER).is_none());
        allocations
    });
    assert_eq!(costs[0], costs[1], "ordinary capture must not stringify history");
}

// The display owner stages proof independently of search. Equal text must preserve the exact
// demand and ready credit; style changes and pinning must carry both inputs without new bytes.
#[test]
fn owner_recovery_demand_survives_overlay_style_and_viewport_changes() {
    use crate::app::redraw::redraw_dispatch_tests::{paced_owners, test_base};
    use sonicterm_ui::search::SearchState;

    let (mut app, main, child) = paced_owners(test_base());
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.reconcile_display_views();
        let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.parser.lock().resize(20, 2);
        pane.display_resized();
        write_output(pane, b"proof\r\nnext\r\nlast");
        assert!(pane.adopt_display_view());
        let ordinary = pane.display_view().unwrap().clone();
        assert!(ordinary.request().recovery_marker.is_none());
        assert!(ordinary.payload.recovery_proof.is_none());

        let key = pane.display_key();
        pane.request_recovery_marker(key, pane_id, Some(MARKER));
        let demand = pane.publication.requested_view().unwrap();
        assert!(pane.service_local_view());
        let equal = String::from(MARKER);
        pane.request_recovery_marker(key, pane_id, Some(&equal));
        assert!(demand.ptr_eq(&pane.publication.requested_view().unwrap()));
        assert!(pane.publication.has_ready());
        assert!(pane.adopt_display_view());
        let tail = pane.display_view().unwrap().clone();
        assert_eq!(tail.output_generation, ordinary.output_generation);
        let hidden = tail.payload.recovery_mark(pane_id, MARKER).unwrap();
        assert_eq!((hidden.marker_rows, hidden.visible), (1, false));
        pane.request_recovery_marker(key, pane_id, Some(MARKER));
        assert!(!pane.adopt_display_view());
        assert!(Arc::ptr_eq(&tail, pane.display_view().unwrap()));

        let mut search = SearchState::new();
        search.bind_pane(pane_id);
        search.set_query("next", pane.parser.lock().grid());
        pane.request_overlay_view(key, pane_id, Some(&mut search), 0, None, None);
        assert!(pane.adopt_display_view());
        let overlay = pane.display_view().unwrap().request().overlay.clone().unwrap();
        assert_eq!(
            pane.display_view().unwrap().payload.recovery_mark(pane_id, MARKER),
            Some(hidden)
        );
        pane.display_changed();
        pane.request_view(pane.display_key());
        assert!(pane.adopt_display_view());
        assert_eq!(
            pane.display_view().unwrap().payload.recovery_mark(pane_id, MARKER),
            Some(hidden)
        );
        pane.pin_viewport_top(Some(0));
        let pinned = pane.display_view().unwrap();
        assert_eq!(pinned.output_generation, ordinary.output_generation);
        assert_eq!(pinned.payload.viewport_top_abs, Some(0));
        assert!(pinned.payload.recovery_mark(pane_id, MARKER).unwrap().visible);
        assert!(Arc::ptr_eq(&overlay, pinned.request().overlay.as_ref().unwrap()));

        // Withdrawing only the marker must not revoke the live search or let a later restage scan.
        pane.request_recovery_marker(pane.display_key(), pane_id, None);
        assert!(pane.adopt_display_view());
        let withdrawn = pane.display_view().unwrap();
        assert!(withdrawn.request().recovery_marker.is_none());
        assert!(withdrawn.payload.recovery_proof.is_none());
        assert!(Arc::ptr_eq(&overlay, withdrawn.request().overlay.as_ref().unwrap()));
        pane.pin_viewport_top(None);
        assert!(pane.display_view().unwrap().payload.recovery_proof.is_none());
    }
}

// Hide revokes demand without changing the key. Drain only the preceding commit's credit
// so a late arm cannot hide its wake behind one already owed to the producer.
#[test]
fn owner_recovery_late_arm_cannot_revive_a_hidden_pane() {
    let mut pane = marker_pane();
    pane.activate_display();
    let key = pane.display_key();
    let producer = pane.view_producer.try_recv().unwrap();
    producer.wakeups().try_recv().unwrap();
    pane.hide_display();
    assert_eq!(pane.display_key(), key);
    assert!(producer.wakeups().is_empty());
    pane.request_recovery_marker(key, PROOF_PANE, Some(MARKER));
    let hidden = (
        pane.publication.requested_view().is_some(),
        producer.wakeups().len(),
        pane.publication.has_ready(),
        pane.committed_view(key).is_some(),
    );
    pane.return_producer.try_send(producer).unwrap();
    pane.activate_display();
    let shown = pane.display_view().unwrap();
    assert_eq!(shown.key(), key);
    let revived =
        (shown.request().recovery_marker.is_some(), shown.payload.recovery_proof.is_some());
    assert_eq!((hidden, revived), ((false, 0, false, false), (false, false)));
}

// A queued style or viewport change can leave the same owner and PTY. Test both stale
// enrollment and stale withdrawal against an already built replacement, before acceptance.
#[test]
fn owner_recovery_stale_projection_cannot_replace_staged_demand() {
    let mut failures = Vec::new();
    for viewport in [false, true] {
        for withdraw in [false, true] {
            let mut pane = marker_pane();
            write_output(&pane, b"proof\r\nnext\r\nlast");
            pane.activate_display();
            let stale = pane.display_key();
            if withdraw {
                pane.request_recovery_marker(stale, PROOF_PANE, Some(MARKER));
                assert!(pane.adopt_display_view());
            } else {
                // Re-show at the same key, then stage a change before the old arm arrives.
                pane.hide_display();
                pane.activate_display();
                assert_eq!(pane.display_key(), stale);
            }
            let producer = pane.view_producer.try_recv().unwrap();
            if viewport {
                pane.pin_viewport_top(Some(0));
            } else {
                pane.display_changed();
                assert!(!pane.adopt_display_view());
            }
            let current = pane.display_key();
            assert_ne!(current, stale);
            let demand = pane.publication.requested_view().unwrap();
            assert_eq!(demand.upgrade().unwrap().key, current);
            pane.return_producer.try_send(producer).unwrap();
            assert!(pane.service_local_view());
            let producer = pane.view_producer.try_recv().unwrap();
            assert!(producer.wakeups().is_empty());
            pane.request_recovery_marker(stale, PROOF_PANE, (!withdraw).then_some(MARKER));
            let same = pane.publication.requested_view().is_some_and(|next| demand.ptr_eq(&next));
            let ready = pane.publication.has_ready();
            let wakes = producer.wakeups().len();
            pane.return_producer.try_send(producer).unwrap();
            if !same || !ready || wakes != 0 {
                failures.push((viewport, withdraw, same, ready, wakes));
                continue;
            }
            assert!(pane.adopt_display_view());
            let view = pane.display_view().unwrap();
            assert_eq!(view.key(), current);
            assert_eq!(view.payload.recovery_mark(PROOF_PANE, MARKER).is_some(), withdraw);
        }
    }
    assert!(failures.is_empty(), "(viewport, withdraw, same, ready, wakes): {failures:?}");
}

// The same pane can return to the same slot after detachment. Neither the retained marker
// nor a late command from the former owner may arm the replacement display binding.
#[test]
fn owner_recovery_demand_is_revoked_on_detach_in_both_roles() {
    use crate::app::redraw::redraw_dispatch_tests::{paced_owners, test_base};

    let (mut app, main, child) = paced_owners(test_base());
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.reconcile_display_views();
        let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
        let pane = window.panes.get_mut(&pane_id).unwrap();
        let old = pane.display_key();
        pane.request_recovery_marker(old, pane_id, Some(MARKER));
        assert!(pane.adopt_display_view());
        assert!(pane.display_view().unwrap().payload.recovery_proof.is_some());
        let detached = window.remove_pane(pane_id).unwrap();
        assert!(detached.pane().publication.requested_view().is_none());
        assert!(window.panes.attach(detached).is_ok());
        window.reconcile_display_views();
        let pane = window.panes.get_mut(&pane_id).unwrap();
        assert_ne!(pane.display_key().owner_epoch, old.owner_epoch);
        let ordinary = pane.display_view().unwrap().clone();
        assert!(ordinary.request().recovery_marker.is_none());
        assert!(ordinary.payload.recovery_proof.is_none());
        pane.request_recovery_marker(old, pane_id, Some(MARKER));
        assert!(!pane.adopt_display_view());
        assert!(Arc::ptr_eq(&ordinary, pane.display_view().unwrap()));
        // The new binding can enroll independently; a stale withdrawal cannot cancel it.
        pane.request_recovery_marker(pane.display_key(), pane_id, Some(MARKER));
        pane.request_recovery_marker(old, pane_id, None);
        assert!(pane.adopt_display_view());
        assert!(pane.display_view().unwrap().payload.recovery_mark(pane_id, MARKER).is_some());
    }
}

// Without an enrolled probe the consumer must return before allocating marker strings or
// evidence, even when a frame contains text matching the smoke marker.
#[test]
fn ordinary_display_frames_do_not_collect_recovery_evidence() {
    use crate::app::redraw::redraw_dispatch_tests::{paced_owners, test_base};
    use sonicterm_ui::pane::Rect;

    let (mut app, main, child) = paced_owners(test_base());
    let smoke = RuntimeSmokeState::new(42);
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.reconcile_display_views();
        let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
        let pane = window.panes.get_mut(&pane_id).unwrap();
        write_output(pane, smoke.marker().as_bytes());
        assert!(pane.adopt_display_view());
        let outer = Rect::new(0.0, 0.0, 800.0, 480.0);
        let frame = DisplayFrame::capture(window, outer).unwrap().unwrap();
        let entry = &frame.entries[frame.active_pos];
        assert!(entry.view.request().recovery_marker.is_none());
        assert!(entry.view.payload.recovery_proof.is_none());
        let _held = window.panes[&pane_id].parser.lock();
        let counter = CountAllocations::start();
        let sample = smoke.frozen_recovery_marker_sample(owner, &frame);
        assert_eq!(counter.count(), 0);
        assert!(sample.is_none());
    }
}

// Real exit probes require idle PTYs. The isolated fixture bounds their teardown and owns
// no VT worker, so each publication and the later live rewrite are under test control.
#[cfg(any(unix, windows))]
#[test]
fn real_pty_frozen_recovery_samples_only_the_drawn_windows_proof_panes() {
    use crate::app::{mod_tests::input_test_windows, next_pane_id, pty_test_support::isolated};
    use sonicterm_cfg::keymap::Direction;
    use sonicterm_gpu::core::SkipReason;
    use sonicterm_ui::pane::Rect;

    if isolated() {
        return;
    }
    let (mut app, [main, child, _]) = input_test_windows();
    let mut smoke = RuntimeSmokeState::new(42);
    smoke.marker = MARKER.to_owned();
    smoke.scenario = super::super::RuntimeSmokeScenario::DeviceRecovery;
    smoke.phase = RuntimeSmokePhase::RecoveryReady;
    let mut probe = RecoveryProbe::new(Instant::now());
    probe.original_generation = 7;
    probe.stage = Stage::Recovering;
    for ((owner, pane_id), side) in [(main, Direction::Right), (child, Direction::Left)] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let sibling = next_pane_id();
        assert!(window.tab_states[0].tree.split(pane_id, side, sibling));
        // A focus change does not transfer enrollment to the newly active sibling.
        window.tab_states[0].active_pane = sibling;
        window.panes.attach_new(sibling, marker_pane());
        window.reconcile_display_views();
        // Both entries have convincing marker facts. Only the enrolled pane may be sampled.
        for id in [pane_id, sibling] {
            let pane = window.panes.get_mut(&id).unwrap();
            pane.parser.lock().resize(20, 2);
            pane.display_resized();
            write_output(pane, b"proof\r\nnext\r\nlast");
            pane.request_recovery_marker(pane.display_key(), id, Some(MARKER));
            assert!(pane.adopt_display_view());
        }
        let pty = window.panes[&pane_id].pty.as_ref().unwrap();
        probe.panes.push(PaneProof {
            window: owner,
            pane: pane_id,
            pid: pty.pid().unwrap(),
            exit: pty.child_exit_probe(),
            marker_rows: 0,
            presented_generation: None,
        });
    }
    let outer = Rect::new(0.0, 0.0, 800.0, 480.0);
    let frame = DisplayFrame::capture(&app.registry.windows[&main.0], outer).unwrap().unwrap();
    assert!(smoke.frozen_recovery_marker_sample(main.0, &frame).is_none());
    smoke.recovery_probe = Some(probe);
    for (index, ((owner, pane_id), other)) in
        [(main, child.0), (child, main.0)].into_iter().enumerate()
    {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let hidden = DisplayFrame::capture(window, outer).unwrap().unwrap();
        let pane = window.panes.get_mut(&pane_id).unwrap();
        pane.pin_viewport_top(Some(0));
        let pinned = DisplayFrame::capture(window, outer).unwrap().unwrap();
        for entry in &pinned.entries {
            let pane = window.panes.get_mut(&entry.id).unwrap();
            pane.pin_viewport_top(None);
            write_output(pane, b"\r\nproof");
            assert!(pane.adopt_display_view());
        }
        let drawn = DisplayFrame::capture(window, outer).unwrap().unwrap();
        assert_eq!(drawn.entries.len(), 2);
        for entry in &drawn.entries {
            let mark = entry.view.payload.recovery_mark(entry.id, MARKER).unwrap();
            assert_eq!((mark.marker_rows, mark.visible), (2, true));
            write_output(&window.panes[&entry.id], b"\x1b[2J\x1b[3J\x1b[Hother");
        }
        // Hold both live parsers in pane order. Each window puts its proof at a different
        // frame index, so neither the first entry nor the focused entry is an oracle.
        let first = drawn.entries[0].id;
        let second = drawn.entries[1].id;
        let _first = window.panes[&first.min(second)].parser.lock();
        let _second = window.panes[&first.max(second)].parser.lock();
        let wrong = smoke.frozen_recovery_marker_sample(other, &drawn).unwrap();
        assert!(wrong.marks.is_empty());
        // The live grid contains this other string, but the frame never requested its proof.
        smoke.marker = "other".to_owned();
        assert!(smoke.frozen_recovery_marker_sample(owner, &drawn).unwrap().marks.is_empty());
        smoke.marker = MARKER.to_owned();
        let sample = smoke.frozen_recovery_marker_sample(owner, &hidden).unwrap();
        assert_eq!(sample.marks, [RecoveryMark { pane: pane_id, marker_rows: 1, visible: false }]);
        smoke.observe_recovery_frame(owner, 8, &sample, &PresentOutcome::Presented);
        let proof = &mut smoke.recovery_probe.as_mut().unwrap().panes[index];
        assert_eq!(proof.presented_generation, None);
        proof.marker_rows = 1;
        let sample = smoke.frozen_recovery_marker_sample(owner, &pinned).unwrap();
        assert_eq!(sample.marks, [RecoveryMark { pane: pane_id, marker_rows: 1, visible: true }]);
        smoke.observe_recovery_frame(owner, 8, &sample, &PresentOutcome::Presented);
        assert_eq!(smoke.recovery_probe.as_ref().unwrap().panes[index].presented_generation, None);

        let fresh = smoke.frozen_recovery_marker_sample(owner, &drawn).unwrap();
        assert_eq!(fresh.marks, [RecoveryMark { pane: pane_id, marker_rows: 2, visible: true }]);
        smoke.observe_recovery_frame(other, 8, &fresh, &PresentOutcome::Presented);
        smoke.observe_recovery_frame(owner, 7, &fresh, &PresentOutcome::Presented);
        smoke.observe_recovery_frame(owner, 8, &fresh, &PresentOutcome::CachedReblit);
        smoke.observe_recovery_frame(owner, 8, &fresh, &PresentOutcome::Skipped(SkipReason::Noop));
        assert_eq!(smoke.recovery_probe.as_ref().unwrap().panes[index].presented_generation, None);
        smoke.observe_recovery_frame(owner, 8, &fresh, &PresentOutcome::Presented);
        assert_eq!(
            smoke.recovery_probe.as_ref().unwrap().panes[index].presented_generation,
            Some(8)
        );
    }
}
