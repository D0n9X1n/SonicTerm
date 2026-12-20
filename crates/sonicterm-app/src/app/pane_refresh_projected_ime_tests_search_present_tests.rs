//! Search timing through the shared renderer callback, not a direct call to the counter.

use super::*;
use crate::app::pty_test_support::isolated;
use sonicterm_gpu::field_geometry::{FieldRect, FieldText};
use sonicterm_render_model::{AckReceipt, AckRows};
use std::cell::Cell;
use std::time::{Duration, Instant};

// Only the absent renderer's return clock and presented field geometry are supplied.
// A visible caret can belong to the palette; the fixture does not decide who gets credit.
#[derive(Clone, Copy)]
struct Observation {
    owner: WindowId,
    returned_at: Option<Instant>,
    caret: Option<FieldRect>,
}

thread_local! {
    static OBSERVATION: Cell<Option<Observation>> = const { Cell::new(None) };
    static CLOCK_READS: Cell<usize> = const { Cell::new(0) };
}

// A missing observation must never turn into a timing sample from another owner.
pub(in crate::app::pane_refresh) fn returned_at(owner: WindowId) -> Option<Instant> {
    CLOCK_READS.set(CLOCK_READS.get() + 1);
    OBSERVATION.get().filter(|sample| sample.owner == owner)?.returned_at
}

// IME still needs the caret when no latency measurement is armed.
pub(in crate::app::pane_refresh) fn field_caret(owner: WindowId) -> Option<FieldRect> {
    OBSERVATION.get().filter(|sample| sample.owner == owner)?.caret
}

struct ObservationScope;

impl Drop for ObservationScope {
    // Lifecycle: a failed callback must not leave synthetic evidence on a reused thread.
    fn drop(&mut self) {
        OBSERVATION.set(None);
    }
}

fn pending(app: &App, owner: WindowId) -> Option<(u64, Instant)> {
    let window = &app.registry.windows[&owner];
    window.tab_states[window.tabs.active_index()].pending_search_edit
}

fn histogram(app: &App) -> (u64, u64) {
    let record = app.frame_counters_snapshot().unwrap().app;
    (
        record.histogram_count("search_edit_to_present").unwrap(),
        record.histogram_sum_us("search_edit_to_present").unwrap(),
    )
}

// Give both windows a real pending edit. Replace only its clock origin so a wall-clock
// read or a pre-render dispatch sample cannot accidentally satisfy the duration oracle.
fn fixture(child: bool) -> (App, WindowId, WindowId, DisplayFrame) {
    let (mut app, owner, peer, _) = ime_projection(child);
    let _foreign = prepare_search(&mut app, peer);
    let frame = prepare_search(&mut app, owner);
    assert_eq!(app.registry.frontmost_window, Some(peer));
    assert_eq!(frame.active_pos, 1);
    assert!(pending(&app, peer).is_some());
    let started = app.dispatch_now();
    let tab = &mut app.registry.windows.get_mut(&owner).unwrap().tab_states[frame.tab_index];
    let edit = tab.pending_search_edit.as_mut().unwrap();
    assert_eq!(edit.0, frame.entries[1].id);
    edit.1 = started;
    assert_eq!(histogram(&app), (0, 0));
    (app, owner, peer, frame)
}

// A source without a renderer-return slot cannot preserve evidence across callback housekeeping.
fn return_slot<'frame>(
    source: &crate::app::frame_projection::ProjectedSource<'frame>,
) -> Option<&'frame Cell<Option<Instant>>> {
    source.search_return
}

// Exercise the actual return selector even when the callback cannot pass it a recorded value.
fn select_return(
    app: &App,
    owner: WindowId,
    outcome: &PresentOutcome,
    recorded: Option<Instant>,
) -> Option<Instant> {
    app.projected_search_return(owner, outcome, recorded)
}

// A positive receipt makes settlement run the post callback, where both clocks advance
// again. Sampling the return clock there instead of immediately after render is observable.
fn draw(
    app: &mut App,
    owner: WindowId,
    peer: WindowId,
    frame: &DisplayFrame,
    outcome: PresentOutcome,
    case: &str,
) {
    let active = &frame.entries[frame.active_pos];
    let prior = pending(app, owner);
    let other = pending(app, peer);
    let before = app.frame_counters.as_ref().map(|_| histogram(app));
    let expected = FrameSettlement::of(&outcome);
    let base = app.dispatch_now();
    let returned = base + Duration::from_micros(17_321);
    let settled = at_ms(base, 43);
    let caret = (case != "pending").then_some(FieldRect { x: 81.0, y: 9.0, w: 1.0, h: 20.0 });
    let _scope = ObservationScope;
    assert!(OBSERVATION.get().is_none());
    CLOCK_READS.set(0);
    set_fake_now(at_ms(base, 3));
    assert!(app.admit_published_redraw(owner, active.id, active.view.key()));
    set_fake_now(at_ms(base, 7));
    if case == "same text" {
        // Remove only the newer live hit so retyping preserves the painted match count.
        app.__test_pane_worker(owner, active.id)
            .unwrap()
            .batch(b"\x1b[2;1H\x1b[2K\x1b[9;12H", at_ms(base, 7));
    }
    let window = &app.registry.windows[&owner];
    let parsers = [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].parser));
    let images =
        [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].inline_images));
    // Lock order: hold both parsers through settlement; lock image stores only inside the draw.
    let live = parsers.each_ref().map(|parser| parser.lock());
    let totals = Arc::new(DispatchTotals::default());
    let dispatch = DispatchScope::enter(Some(Arc::clone(&totals)));
    let mut wake = None;
    let mut armed = false;
    let result = app
        .present_projected(
            owner,
            frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                let media = images.each_ref().map(|store| store.try_lock().unwrap());
                assert_eq!(source.active, active.id);
                assert!(source.panes[1].belongs_to(active));
                assert_eq!(pending(app, owner), prior);
                assert_eq!(app.frame_counters.as_ref().map(|_| histogram(app)), before);
                assert!(media[1].is_empty());
                let slot = return_slot(&source);
                armed = slot.is_some();
                assert!(slot.is_none_or(|stamp| stamp.get().is_none()));
                let receipt = source.lend(|panes| {
                    let pane = &panes[1];
                    assert!(pane.is_active && pane.id == active.id);
                    assert_ne!(pane.grid.cursor().row, live[1].grid().cursor.row);
                    AckReceipt::from_read(1, active.id, pane.grid, AckRows::All)
                });
                let window = app.registry.windows.get_mut(&owner).unwrap();
                assert!(frame.is_current(window));
                let tab = &mut window.tab_states[frame.tab_index];
                let search = tab.search.as_mut().unwrap();
                assert_eq!(search.matches.len(), 1, "only the projected hit was adopted");
                match case {
                    "stale" => window.panes[&frame.entries[0].id].display_changed(),
                    "hidden" => window.hidden = true,
                    "missing" => tab.search = None,
                    "replacement" => tab.pending_search_edit = Some((active.id, at_ms(base, 11))),
                    "same text" | "new text" => {
                        // Retype against a single-hit grid so the equal edit has the exact painted
                        // label, match counter and caret. Only its edit identity changed.
                        let epoch = search.query_epoch();
                        let painted = FieldText::search(search, "");
                        let query = if case == "same text" { "hit" } else { "new" };
                        search.set_query(query, live[1].grid());
                        search.anchor_to_viewport(0);
                        assert_ne!(search.query_epoch(), epoch);
                        assert_eq!(FieldText::search(search, "") == painted, case == "same text");
                    }
                    _ => {}
                }
                assert_eq!(frame.is_current(window), case != "stale");
                set_fake_now(at_ms(base, 13));
                OBSERVATION.set(Some(Observation {
                    owner,
                    returned_at: (case != "no timestamp").then_some(returned),
                    caret,
                }));
                if case == "housekeeping" {
                    // Record the renderer boundary first. By callback return the observed clock
                    // has advanced again, independently of the later receipt-posting delay.
                    if let Some(stamp) = slot {
                        stamp.set(Some(returned));
                    }
                    let mut sample = OBSERVATION.get().unwrap();
                    sample.returned_at = Some(returned + Duration::from_micros(3_000));
                    OBSERVATION.set(Some(sample));
                }
                FrameOutcome { outcome, receipts: vec![receipt] }
            },
            |pane_id, ticket| {
                assert_eq!(pane_id, active.id);
                assert!(wake.replace(ticket).is_none());
                let mut observed = OBSERVATION.get().unwrap();
                observed.returned_at = observed.returned_at.map(|_| settled);
                OBSERVATION.set(Some(observed));
                set_fake_now(settled);
                true
            },
        )
        .unwrap()
        .expect("admitted projection must reach the renderer");
    drop(dispatch);
    drop(live);
    assert_eq!(FrameSettlement::of(&result), expected);
    assert_eq!(wake.is_some(), expected == FrameSettlement::Presented);
    assert_eq!((totals.locks.load(Ordering::Relaxed), totals.wait.snapshot().count()), (0, 0));
    assert_eq!(pending(app, peer), other);
    assert!(field_caret(peer).is_none());
    assert_eq!(field_caret(owner), caret);
    assert!(CLOCK_READS.get() <= 1, "do not poll for a return timestamp");
    if before.is_none() || prior.is_none() {
        assert_eq!(CLOCK_READS.get(), 0, "no timed edit is armed");
    }
    if before.is_none() || prior.is_none() || case == "palette" {
        assert!(!armed, "only an owned, counted search edit gets a slot");
        assert_eq!(CLOCK_READS.get(), 0);
    }
    if case == "housekeeping" {
        assert_eq!(histogram(app), (1, 17_321), "must end at the renderer return");
        assert_eq!(armed, prior.is_some());
        assert_eq!(CLOCK_READS.get(), 0, "recorded evidence wins without another clock read");
    }
    if let Some(ticket) = wake {
        assert_eq!(app.registry.windows[&owner].redraw.last_present, Some(settled));
        // Outside the measured call, prove a late clock read cannot recover the return time.
        assert_eq!(returned_at(owner), (case != "no timestamp").then_some(settled));
        // Drain only the receipt, not the newer worker output, for a repeat of the same lease.
        let pane = app.registry.pane_mut(active.id).unwrap();
        assert!(pane.change_signal.take_local_view_wake(ticket));
        pane.service_local_clearance(active.id);
    }
    set_fake_now(at_ms(base, 100));
}

// Keep a conflicting pending edit and palette on the peer. A second draw of the same
// lease must not add a sample or inherit the other window's edit.
fn check_visible(child: bool) {
    if isolated() {
        return;
    }
    let (mut app, owner, peer, frame) = fixture(child);
    open_palette(&mut app, peer, owner);
    app.__test_set_frontmost_window(Some(peer));
    for _ in 0..2 {
        draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, "visible");
        assert_eq!(histogram(&app), (1, 17_321));
        assert_eq!(pending(&app, owner), None);
    }
}

/// Main search completion uses the return instant, never the later receipt or the peer's field.
#[test]
fn projected_search_present_main_records_renderer_return_once() {
    check_visible(false);
}

/// A child search must complete even with a different active search in the frontmost main window.
#[test]
fn projected_search_present_child_records_renderer_return_once() {
    check_visible(true);
}

/// A hidden first result must not claim the next edit's presentation. Only the later edit
/// contributes to the histogram, even though the earlier one also reached the renderer.
#[test]
fn projected_search_present_only_latest_edit_after_pending_caret() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, peer, first) = fixture(child);
        let prior = pending(&app, owner);
        draw(&mut app, owner, peer, &first, PresentOutcome::Presented, "pending");
        assert_eq!(pending(&app, owner), prior);
        assert_eq!(histogram(&app), (0, 0));
        assert!(app.search_handle_ime_commit(owner, "s"));
        let started = app.dispatch_now();
        let active = first.entries[1].id;
        let mut worker = app.__test_pane_worker(owner, active).unwrap();
        worker.batch(b"\x1b[Hhits\x1b[4;6H", started);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let tab = &mut window.tab_states[first.tab_index];
        assert_eq!(tab.search.as_ref().unwrap().query, "hits");
        assert_ne!(tab.pending_search_edit, prior);
        let edit = tab.pending_search_edit.as_mut().unwrap();
        assert_eq!(edit.0, active);
        edit.1 = started;
        assert!(window.panes.get_mut(&active).unwrap().adopt_display_view_at(started));
        assert!(!first.is_current(window));
        let frame =
            DisplayFrame::capture(window, Rect::new(16.0, 37.0, 1680.0, 486.0)).unwrap().unwrap();
        worker.batch(b"\x1b[9;12H", at_ms(started, 1));
        draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, "visible");
        assert_eq!(histogram(&app), (1, 17_321));
        assert_eq!(pending(&app, owner), None);
    }
}

/// A pending token from a sibling pane is discarded, never credited to the active leaf.
#[test]
fn projected_search_present_discards_wrong_pane_without_a_sample() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, peer, frame) = fixture(child);
        let tab = &mut app.registry.windows.get_mut(&owner).unwrap().tab_states[frame.tab_index];
        tab.pending_search_edit.as_mut().unwrap().0 = frame.entries[0].id;
        draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, "visible");
        assert_eq!(histogram(&app), (0, 0));
        assert_eq!(pending(&app, owner), None);
    }
}

/// A visible palette caret is not a search caret. Pending geometry must not fall back to
/// terminal IME, and a missing timestamp cannot be replaced by the dispatch clock.
#[test]
fn projected_search_present_requires_visible_current_owner_and_timestamp() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        for case in ["pending", "missing", "palette", "hidden", "no timestamp", "stale"] {
            let (mut app, owner, peer, frame) = fixture(child);
            if case == "palette" {
                open_palette(&mut app, owner, peer);
            }
            let prior = pending(&app, owner);
            draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, case);
            assert_eq!(histogram(&app), (0, 0), "{case}");
            assert_eq!(pending(&app, owner), prior, "{case}");
        }
    }
}

/// Changing the pending edit or the query during render must not credit either the old
/// or the new edit, even if the renderer can still locate an identical query's caret.
#[test]
fn projected_search_present_rejects_replaced_edit_and_same_text_epoch() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        for case in ["replacement", "same text", "new text"] {
            let (mut app, owner, peer, frame) = fixture(child);
            let prior = pending(&app, owner);
            let replacement = (frame.entries[1].id, at_ms(app.dispatch_now(), 11));
            draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, case);
            assert_eq!(histogram(&app), (0, 0), "{case}");
            let expected = if case == "replacement" { Some(replacement) } else { prior };
            assert_eq!(pending(&app, owner), expected, "{case}");
        }
    }
}

/// A real return stamp must win over the later headless observation in both roles. Reusing
/// the same lease after the edit settles must not arm a second slot or read either clock.
#[test]
fn projected_search_present_native_return_precedes_callback_housekeeping() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, peer, frame) = fixture(child);
        open_palette(&mut app, peer, owner);
        app.__test_set_frontmost_window(Some(peer));
        for _ in 0..2 {
            draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, "housekeeping");
            assert_eq!(histogram(&app), (1, 17_321));
            assert_eq!(pending(&app, owner), None);
        }
    }
}

/// No clock may stand in for missing renderer evidence. A supplied stamp must be selected
/// before consulting the optional headless observation, never after a fallback clock read.
#[test]
fn projected_search_present_native_selector_requires_return_evidence() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        let (app, owner, peer, _) = fixture(child);
        let _scope = ObservationScope;
        let recorded = at_ms(app.dispatch_now(), 17);
        OBSERVATION.set(Some(Observation {
            owner: peer,
            returned_at: Some(recorded),
            caret: None,
        }));
        assert_eq!(select_return(&app, owner, &PresentOutcome::Presented, None), None);
        CLOCK_READS.set(0);
        assert_eq!(
            select_return(&app, owner, &PresentOutcome::Presented, Some(recorded)),
            Some(recorded)
        );
        assert_eq!(CLOCK_READS.get(), 0);
    }
}

/// The live renderer path cannot invent a timestamp when the adapter did not record one.
#[test]
fn projected_search_present_native_selector_has_no_fallback_clock() {
    let (_, bare) = crate::app::source_scan_support::code_views(include_str!("pane_refresh.rs"));
    let body = bare
        .split_once("fn projected_search_return(")
        .unwrap()
        .1
        .split_once("\n    }\n")
        .unwrap()
        .0;
    let compact: String = body.split_whitespace().collect();
    for clock in ["frame_clock_start(", "Instant::now", "dispatch_now("] {
        assert!(!compact.contains(clock), "unrecorded return uses {clock}");
    }
    let observation = compact.find("search_present_tests::returned_at(").unwrap();
    assert!(compact[..observation].contains(".renderer.is_none()"));
}

/// Nonpresentations cannot finish the edit even with matching geometry and a row receipt.
#[test]
fn projected_search_present_nonpresentations_preserve_pending_edit() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        for outcome in [
            PresentOutcome::CachedReblit,
            PresentOutcome::Skipped(SkipReason::NoPanes),
            PresentOutcome::Skipped(SkipReason::Unchanged),
            PresentOutcome::Skipped(SkipReason::Noop),
            PresentOutcome::AtlasRetry,
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout),
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Occluded),
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Outdated),
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Suboptimal),
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::SurfaceLost),
            PresentOutcome::Failed(anyhow::anyhow!("presentation failed")),
            PresentOutcome::RenderingUnavailable(SuspendedContext {
                generation: 2,
                gate: DeviceGate { state: DeviceState::Lost, destroy_requested: false },
                reports_stop: true,
            }),
        ] {
            let (mut app, owner, peer, frame) = fixture(child);
            let prior = pending(&app, owner);
            // A stray recorded stamp must fail at the selector, not just the later IME gate.
            CLOCK_READS.set(0);
            assert_eq!(select_return(&app, owner, &outcome, Some(app.dispatch_now())), None);
            assert_eq!(CLOCK_READS.get(), 0);
            draw(&mut app, owner, peer, &frame, outcome, "visible");
            assert_eq!(histogram(&app), (0, 0));
            assert_eq!(pending(&app, owner), prior);
        }
    }
}

/// Disabling instrumentation cannot consume a pending edit or silently enable counters.
#[test]
fn projected_search_present_disabled_counters_leave_pending_untouched() {
    if isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, peer, frame) = fixture(child);
        let prior = pending(&app, owner);
        app.frame_counters = None;
        for window in app.registry.windows.values_mut() {
            window.redraw.frame_counters = None;
        }
        draw(&mut app, owner, peer, &frame, PresentOutcome::Presented, "visible");
        assert!(app.frame_counters_snapshot().is_none());
        assert_eq!(pending(&app, owner), prior);
    }
}
