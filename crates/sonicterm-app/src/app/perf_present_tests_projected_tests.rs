//! Projected attribution through the App bridge. Only the renderer observations are supplied
//! by the fixture; the frame, watches, admission, settlement and log subscriber are real.

use super::*;
use crate::app::redraw::redraw_dispatch_tests::{
    at_ms, counters_of, paced_owners, set_fake_now, test_base,
};
use crate::app::redraw::FrameSettlement;
use sonicterm_gpu::core::{FrameOutcome, PresentOutcome, SkipReason, SurfaceRetryReason};
use sonicterm_gpu::frame_stats::{FrameStats, FrameStatsSink};
use std::cell::{Cell, RefCell};

// Only this thread's explicitly enrolled owner can supply a renderer observation.
// A missing sink differs from losing the renderer entirely during the callback.
#[derive(Clone)]
pub(in crate::app::perf_present) struct Evidence {
    pub sink: Option<FrameStatsSink>,
    pub device: u64,
    pub sequence: u64,
    pub usable: bool,
}

thread_local! {
    static SAMPLE: RefCell<Option<(WindowId, Evidence)>> = const { RefCell::new(None) };
    static READS: Cell<usize> = const { Cell::new(0) };
    pub(in crate::app::perf_present) static SCANS: Cell<usize> = const { Cell::new(0) };
}

// Only an explicitly enrolled headless owner supplies evidence. Keep the sink alive by
// cloning the handle, not by exposing the address of its statistics or reading them.
pub(in crate::app::perf_present) fn sample(owner: WindowId) -> Option<Evidence> {
    READS.set(READS.get() + 1);
    SAMPLE.with_borrow(|slot| {
        slot.as_ref().filter(|(id, _)| *id == owner).map(|(_, sample)| sample.clone())
    })
}

struct SampleScope;

impl Drop for SampleScope {
    // Lifecycle: a panic inside a callback must not leave evidence armed on a reused thread.
    fn drop(&mut self) {
        SAMPLE.set(None);
    }
}

fn install(owner: WindowId, sequence: u64) -> SampleScope {
    let evidence =
        Evidence { sink: Some(FrameStatsSink::default()), device: 7, sequence, usable: true };
    assert!(SAMPLE.replace(Some((owner, evidence))).is_none());
    SCANS.set(0);
    SampleScope
}

// One fresh admitted lease per outcome prevents pacing or an inherited watch budget
// from hiding a bad commit. Live output disagrees with the immutable sentinel and reset.
fn check_attempt(case: &str, outcome: PresentOutcome) {
    let base = test_base();
    let (mut app, main, child) = paced_owners(base);
    let owner = if case == "child" { child } else { main };
    let pane = app.__test_child_active_pane(owner).unwrap();
    let arm = |app: &mut App| app.arm_s10_attribution(pane, "DONE", "perf$ ", 1).unwrap();
    let arming = arm(&mut app);
    app.registry.windows.get_mut(&owner).unwrap().reconcile_display_views();
    let mut worker = app.__test_pane_worker(owner, pane).unwrap();
    worker.batch(b"\x1b[?2026hDONE\x1b[?2026l", base);
    assert!(app.registry.pane_mut(pane).unwrap().adopt_display_view_at(base));
    let frame = display_frame(&app, owner);
    let entry = &frame.entries[frame.active_pos];
    worker.batch(b"\x1b[?2026h\x1b[2J\x1b[12;1Hperf$ \x1b[?2026l", at_ms(base, 1));
    if case == "superseded" {
        // Freeze the newer batch before projection. A ready slot alone must not displace
        // the admitted sentinel; the callback simulates only the UI's same-key swap.
        assert!(app.registry.pane_mut(pane).unwrap().service_local_view());
    }
    assert!(frame.is_current(&app.registry.windows[&owner]));
    set_fake_now(at_ms(base, 100));
    assert!(app.admit_published_redraw(owner, pane, entry.view.key()));
    let expected = FrameSettlement::of(&outcome);
    let prior = if matches!(case, "overflow" | "saturated") { u64::MAX } else { 40 };
    let _scope = install(owner, prior);
    let mut after = sample(owner).unwrap();
    if case == "lost before" {
        SAMPLE.with_borrow_mut(|slot| slot.as_mut().unwrap().1.usable = false);
    } else if case == "missing before" {
        SAMPLE.set(None);
    } else if case == "no sink before" {
        SAMPLE.with_borrow_mut(|slot| slot.as_mut().unwrap().1.sink = None);
    }
    READS.set(0);
    let before = app.frame_counters_snapshot().unwrap().app;
    let dispatch = app.frame_dispatch_scope();
    let text = formatted(|| {
        let returned = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |app, source| {
                    assert!(source.panes[frame.active_pos].belongs_to(entry));
                    assert_eq!(app.frame_counters.as_ref().unwrap().s10_watches[&pane].emitted, 0);
                    if case == "child" {
                        assert_eq!(SCANS.get(), 0, "a child must not sample markers");
                    } else if case == "success" {
                        assert_eq!(SCANS.get(), 2, "sample the frozen markers before rendering");
                        assert_eq!(
                            READS.get(),
                            1,
                            "capture the renderer baseline before rendering"
                        );
                    }
                    after.sequence = 41;
                    match case {
                        "no sink after" => after.sink = None,
                        "swapped" => {
                            // Only the attempt may keep the first sink alive during replacement.
                            SAMPLE.set(None);
                            drop(after.sink.take());
                            after.sink = Some(FrameStatsSink::default());
                        }
                        "device" => after.device += 1,
                        "lost" => after.usable = false,
                        "unchanged" | "saturated" => after.sequence = prior,
                        "regressed" => after.sequence = prior - 1,
                        "jump" => after.sequence = prior + 2,
                        "overflow" => after.sequence = 0,
                        "stale" => app.registry.windows[&owner].panes[&pane].display_changed(),
                        "superseded" => {
                            let state = app.registry.pane_mut(pane).unwrap();
                            let replacement = state.take_ready_view(entry.view.key()).unwrap();
                            assert!(replacement.output_generation > entry.view.output_generation);
                            assert!(!std::sync::Arc::ptr_eq(&replacement, &entry.view));
                            state.install_display_view(&replacement);
                            assert_eq!(
                                app.registry.pane(pane).unwrap().display_key(),
                                entry.view.key()
                            );
                        }
                        "owner" => app.registry.main_window_id = Some(child),
                        "rearm" => assert_ne!(arm(app), arming),
                        "disarm" => app.disarm_s10_attribution(pane),
                        _ => {}
                    }
                    assert_eq!(
                        frame.is_current(&app.registry.windows[&owner]),
                        !matches!(case, "superseded" | "stale")
                    );
                    SAMPLE.set((case != "missing after").then(|| (owner, after.clone())));
                    set_fake_now(at_ms(base, 107));
                    FrameOutcome { outcome, receipts: Vec::new() }
                },
                |_, _| panic!("no receipts"),
            )
            .unwrap()
            .expect("admitted frame reached callback");
        assert_eq!(FrameSettlement::of(&returned), expected);
    });
    drop(dispatch);
    let credit = case == "success";
    let lines: Vec<_> =
        text.lines().filter(|line| line.contains(super::super::PERF_PRESENT_TARGET)).collect();
    assert_eq!(lines.len(), usize::from(credit), "{case}: {text}");
    if credit {
        let expected = format!(
            "WARN sonic::perf_present: perf_present kind=\"present\" arming={arming} seq=41 window=\"main\" \
             pane={pane} resets=1 epoch=1 set=false sentinel=true prompt=false admission=\"closed\""
        );
        assert!(lines[0].ends_with(&expected), "{text}");
        assert_eq!(SCANS.get(), 2, "one sentinel and one prompt scan");
        let delta = app.frame_counters_snapshot().unwrap().app.delta_since(&before);
        for name in ["ui_parser_locks", "ui_guard_custodies", "frame_dispatches", "parser_sections"]
        {
            assert_eq!(delta.count(name), Some(0), "{name}");
        }
        let counters = counters_of(&app, owner);
        assert_eq!((counters.attempts, counters.presented), (1, 1));
        assert_eq!((counters.snapshot_collections, counters.dirt_ack_dropped), (0, 0));
        assert_eq!(app.registry.pane(pane).unwrap().observed_output_generation, 0);
        assert_eq!(app.registry.pane(pane).unwrap().presented_sync_resets, 1);
        assert_eq!(after.sink.as_ref().unwrap().snapshot(), FrameStats::ZERO);
        assert_eq!(READS.get(), 2);
    }
    let watches = &app.frame_counters.as_ref().unwrap().s10_watches;
    if case == "disarm" {
        assert!(!watches.contains_key(&pane));
    } else {
        assert_eq!(watches[&pane].emitted, u64::from(credit), "{case}");
        assert!(!watches[&pane].overflowed);
    }
}

// One successful count advance belongs to the frozen publication, not the newer worker state.
#[test]
fn projected_s10_credits_one_advance_of_the_same_sink_and_device() {
    check_attempt("success", PresentOutcome::Presented);
}

// Even an exact count advance cannot rescue a non-presenting typed outcome.
#[test]
fn projected_s10_nonpresentations_ignore_renderer_progress() {
    for outcome in [
        PresentOutcome::CachedReblit,
        PresentOutcome::Skipped(SkipReason::Unchanged),
        PresentOutcome::AtlasRetry,
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout),
        PresentOutcome::Failed(anyhow::anyhow!("not presented")),
    ] {
        check_attempt("nonpresented", outcome);
    }
}

// Vary one authority at a time. Equal statistics on a different sink are not identity,
// and an identical marker on a replacement watch cannot inherit the earlier attempt.
#[test]
fn projected_s10_rejects_foreign_or_unproven_successes() {
    for case in [
        "missing before",
        "missing after",
        "no sink before",
        "no sink after",
        "swapped",
        "device",
        "lost before",
        "lost",
        "unchanged",
        "regressed",
        "jump",
        "overflow",
        "saturated",
        "child",
        "owner",
        "stale",
        "superseded",
        "rearm",
        "disarm",
    ] {
        check_attempt(case, PresentOutcome::Presented);
    }
}

// Measure only S10's two boundaries: doing nothing must not read any marker or allocate,
// even if the renderer could report progress. An armed positive control exercises both probes.
#[test]
fn projected_s10_disabled_or_unwatched_does_no_work() {
    for enabled in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        if enabled {
            app.force_frame_counters_on().unwrap();
        }
        let pane = app.__test_seed_tab("main");
        let owner = app.registry.main_window_id.unwrap();
        let frame = display_frame(&app, owner);
        let _scope = install(owner, 40);
        let now = test_base();
        let measure = |app: &mut App| {
            SCANS.set(0);
            READS.set(0);
            let counter = CountAllocations::start();
            let attempt = app.begin_projected_s10(owner, &frame, now);
            let armed = attempt.is_some();
            app.finish_projected_s10(owner, &frame, FrameSettlement::Presented, attempt);
            let cost = (counter.count(), counter.peak_bytes());
            drop(counter);
            if !armed {
                assert_eq!(READS.get(), 0, "no renderer evidence needed without a watch");
            }
            (armed, SCANS.get(), cost)
        };
        assert_eq!(app.frame_counters.is_some(), enabled);
        assert_eq!(measure(&mut app), (false, 0, (0, 0)));
        if enabled {
            app.arm_s10_attribution(pane, "DONE", "perf$ ", 1).unwrap();
            let (armed, scans, cost) = measure(&mut app);
            assert!(armed && scans == 2 && cost.0 > 0 && cost.1 > 0);
            app.disarm_s10_attribution(pane);
            assert_eq!(measure(&mut app), (false, 0, (0, 0)));
        }
    }
}

// Only call order and actual native observation sources need source checks. Candidate
// selection, identity, count arithmetic and emission are exercised above.
#[test]
fn projected_s10_bridge_brackets_render_and_commits_after_completion() {
    let bridge = super::projected_method(include_str!("visible_frame.rs"), "present_projected");
    let mut rest = bridge.as_str();
    for call in [
        ".dispatch_now(",
        ".projected_sync_defers(",
        ".snapshot_projected_redraw_at(",
        ".begin_projected_s10(",
        "FrameOutcome{",
        "FrameSettlement::of(",
        ".complete_window_redraw(",
        ".finish_projected_s10(",
    ] {
        assert_eq!(bridge.matches(call).count(), 1, "expected once: {call}");
        rest = rest.split_once(call).unwrap_or_else(|| panic!("out of order: {call}")).1;
    }
}

// A submitted or cached frame is not a successful presentation. Native evidence must
// come from the counting renderer, not a scheduler clock, a parser or an address token.
#[test]
fn projected_s10_native_evidence_uses_the_counting_renderer() {
    let source = include_str!("perf_present.rs");
    let reader = super::projected_method(source, "projected_s10_evidence");
    let begin = super::projected_method(source, "begin_projected_s10");
    let finish = super::projected_method(source, "finish_projected_s10");
    assert!(begin.contains(".frozen_s10_candidates("));
    assert!(finish.contains(".commit_s10_candidates(") && finish.contains(".same_sink("));
    for boundary in [&begin, &finish] {
        assert_eq!(boundary.matches("projected_s10_evidence(").count(), 1);
    }
    for required in [
        ".successful_frame_count()",
        ".device_generation()",
        ".device_accepts_gpu_work()",
        ".frame_stats_sink()",
    ] {
        assert!(reader.contains(required), "missing {required}");
    }
    for forbidden in [
        "present_call_count",
        "Instant::now",
        ".dispatch_now(",
        ".parser",
        ".lock(",
        ".as_ptr(",
        "Arc::as_ptr(",
    ] {
        for body in [&reader, &begin, &finish] {
            assert!(!body.contains(forbidden), "native evidence uses {forbidden}");
        }
    }
    // A cloned handle pins the allocation. Comparing counter values or integer addresses
    // would either lock the sink or allow a later renderer to reuse its address.
    let stats = include_str!("../../../sonicterm-gpu/src/frame_stats.rs");
    let same = super::projected_method(stats, "same_sink");
    assert!(same.contains("Arc::ptr_eq("));
    for forbidden in [".lock(", ".snapshot(", ".identity(", "as_ptr("] {
        assert!(!same.contains(forbidden), "sink identity uses {forbidden}");
    }
}
