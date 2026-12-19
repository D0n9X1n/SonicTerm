use std::sync::{atomic::Ordering, Arc, Mutex};

use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::{Layer, Registry};

use sonicterm_grid::grid::Grid;
use sonicterm_render_model::GridRead;
use sonicterm_ui::pane::Rect;
use sonicterm_vt::vt::{Parser, SyncState};
use winit::window::WindowId;

use super::{line_near_cursor, S10Candidate, S10Line, S10Watch};
use crate::app::sync_frame::SyncAdmission;
use crate::app::visible_frame::DisplayFrame;
use crate::app::App;
use crate::lib_tests::CountAllocations;

/// Records the target of every event, whatever its level.
#[derive(Clone, Default)]
struct TargetLayer {
    targets: Arc<Mutex<Vec<String>>>,
}

impl<S: tracing::Subscriber> Layer<S> for TargetLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        self.targets.lock().expect("not poisoned").push(event.metadata().target().to_string());
    }
}

/// Run `body` with a subscriber that admits every event and return their targets.
fn event_targets(body: impl FnOnce()) -> Vec<String> {
    let layer = TargetLayer::default();
    let subscriber = Registry::default().with(layer.clone());
    sonicterm_logging::test_capture::with_default(subscriber, body);
    let targets = layer.targets.lock().expect("not poisoned").clone();
    targets
}

/// With the frame-counter gate off, arming any pane, seeded or unknown, returns no arming id, so a
/// harness reads attribution as unavailable, and neither arming nor disarming emits a line.
#[test]
fn with_the_gate_off_the_watch_arms_nothing_and_emits_nothing() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    assert!(app.frame_counters.is_none(), "the precondition: no subscriber opened the gate");
    let pane_id = app.__test_seed_tab("s10");
    let mut armed = Vec::new();
    let targets = event_targets(|| {
        armed.push(app.arm_s10_attribution(pane_id, "PERF_DONE 0 0123456789abcdef", "perf$ ", 300));
        armed.push(app.arm_s10_attribution(pane_id + 1_000, "PERF_DONE 0 0", "perf$ ", 1_200));
        app.disarm_s10_attribution(pane_id);
        app.disarm_s10_attribution(pane_id + 1_000);
    });
    assert_eq!(armed, vec![None, None], "no arming id is issued");
    assert!(targets.is_empty(), "no line is emitted: {targets:?}");
}

/// With the gate on, a seeded pane arms with a fresh id each time and re-arming replaces its watch;
/// an unknown pane, an empty or over-long marker and a phase of no updates arm nothing; disarm
/// removes the watch.
#[test]
fn with_the_gate_on_a_pane_arms_with_fresh_ids() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.force_frame_counters_on().expect("no window exists yet");
    let pane_id = app.__test_seed_tab("s10");
    let sentinel = "PERF_DONE 0 0123456789abcdef";
    assert_eq!(app.arm_s10_attribution(pane_id, sentinel, "perf$ ", 300), Some(1));
    assert_eq!(app.arm_s10_attribution(pane_id, sentinel, "perf$ ", 300), Some(2), "re-armed");
    let long = "x".repeat(129);
    let refused = [
        ("unknown pane", app.arm_s10_attribution(pane_id + 1_000, sentinel, "perf$ ", 300)),
        ("empty sentinel", app.arm_s10_attribution(pane_id, "", "perf$ ", 300)),
        ("long sentinel", app.arm_s10_attribution(pane_id, &long, "perf$ ", 300)),
        ("empty prompt", app.arm_s10_attribution(pane_id, sentinel, "", 300)),
        ("long prompt", app.arm_s10_attribution(pane_id, sentinel, &long, 300)),
        ("no updates", app.arm_s10_attribution(pane_id, sentinel, "perf$ ", 0)),
    ];
    for (name, armed) in refused {
        assert_eq!(armed, None, "{name}");
    }
    let watches = |app: &App| app.frame_counters.as_ref().unwrap().s10_watches.len();
    assert_eq!(watches(&app), 1, "one watch per pane");
    let at_limit = "y".repeat(128);
    assert_eq!(app.arm_s10_attribution(pane_id, &at_limit, &at_limit, 1), Some(3), "128 bytes fit");
    app.disarm_s10_attribution(pane_id);
    assert_eq!(watches(&app), 0, "disarm removes the watch");
}

/// The markers are found on the real primary screen restored by an alternate-screen exit, at the
/// saved cursor: the sentinel and the prompt are seen near the cursor, never while the alternate
/// screen shows the workload, and a line more than 8 rows above the cursor is not seen.
#[test]
fn the_markers_are_found_near_the_cursor_after_the_alternate_screen_exits() {
    let sentinel = "PERF_DONE 0 0123456789abcdef";
    let mut parser = Parser::new(Grid::new(40, 24));
    parser.advance(b"READY 0\r\n\x1b[?1049h\x1b[2J\x1b[1;1Hvim view\x1b[24;1Hstatus");
    assert!(!line_near_cursor(parser.grid(), sentinel, 8), "not on the alternate screen");
    parser.advance(b"\x1b[?1049lPERF_DONE 0 0123456789abcdef\r\n");
    assert!(line_near_cursor(parser.grid(), sentinel, 8), "the sentinel on the restored screen");
    assert!(!line_near_cursor(parser.grid(), "perf$ ", 8), "no prompt yet");
    parser.advance(b"perf$ ");
    assert!(line_near_cursor(parser.grid(), "perf$ ", 8), "then the prompt");
    // The prompt is one row below the sentinel, so 8 more line feeds leave the sentinel 9 rows above.
    parser.advance(&b"\r\n".repeat(8));
    assert!(!line_near_cursor(parser.grid(), sentinel, 8), "9 rows above the cursor is too far");
    assert!(line_near_cursor(parser.grid(), sentinel, 9), "and only that far");
}

/// Capture through the window's validated layout and committed publications, not a detached grid.
fn display_frame(app: &App, owner: WindowId) -> DisplayFrame {
    let window = &app.registry.windows[&owner];
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 800.0, 480.0))
        .unwrap()
        .expect("visible panes have committed views");
    assert!(frame.is_current(window));
    frame
}

/// Arm the ordinary main-window watch before any output, using real marker prefixes.
fn watched_main() -> (App, WindowId, u64, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.force_frame_counters_on().unwrap();
    let pane_id = app.__test_seed_tab("watched");
    let owner = app.registry.main_window_id.unwrap();
    let arming = app.arm_s10_attribution(pane_id, "PERF_DONE 0 0", "perf$ ", 1).unwrap();
    (app, owner, pane_id, arming)
}

/// An open update released by a reset can be published only by the producer. Keep its sole
/// credit through adoption so local service cannot substitute a later parser snapshot.
#[cfg(any(windows, unix))]
#[test]
fn frozen_s10_uses_the_accepted_update_while_the_newer_parser_is_locked() {
    use crate::app::pane_publication::PaneView;
    use crate::app::spawn_pane::read_published_sync;

    // Bound a regression that waits on the very parser this thread holds.
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, pane_id, arming) = watched_main();
    let now = crate::app::sync_clock::origin();
    app.registry.windows.get_mut(&owner).unwrap().redraw.last_present = Some(now);
    let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
    let pane = app.registry.pane_mut(pane_id).unwrap();
    let mut producer = pane.view_producer.try_recv().unwrap();
    worker.batch(b"\x1b[?2026h", now);
    worker.batch(b"PERF_DONE 0 0", now);
    worker.batch(b"\x1b[?2026l\x1b[?2026h", now);
    let generation = pane.output_generation.load(Ordering::Acquire);
    assert_eq!(generation, 3);
    producer.service_viewport(
        generation,
        |request| {
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut().freeze_view(request.top);
            let facts = parser.display_facts(&grid);
            Some(PaneView {
                grid,
                facts,
                viewport_top_abs: request.top,
                viewport_anchor: request.anchor,
                overlay: None,
                recovery_proof: None,
            })
        },
        || {},
    );
    assert!(pane.adopt_display_view_at(now));
    pane.return_producer.try_send(producer).unwrap();
    let parser = Arc::clone(&pane.parser);
    let frame = display_frame(&app, owner);
    let view = &frame.entries[0].view;
    assert_eq!(view.output_generation, generation);
    assert_ne!(view.serial, generation, "three batches share one publication");
    let state = SyncState { set: true, epoch: 2, resets: 1 };
    assert_eq!(view.payload.facts.synchronized_output(), state);
    let oracle = app.s10_candidates(owner, std::iter::once((pane_id, &*parser.lock())), now);
    assert_eq!(
        oracle,
        [S10Candidate {
            pane_id,
            state,
            sentinel: true,
            prompt: false,
            admission: SyncAdmission::Credit,
        }]
    );

    // Reverse both markers and close the update without accepting the new generation.
    worker.batch(b"\x1b[?2026l\x1b[2J\x1b[12;1Hperf$ ", now);
    let pane = app.registry.pane(pane_id).unwrap();
    let published = read_published_sync(&pane.sync_word, &pane.sync_deadline_word);
    assert_eq!((published.set, published.resets), (false, 2));
    assert_eq!(pane.output_generation.load(Ordering::Acquire), generation + 1);
    let live = parser.lock();
    let latest = app.s10_candidates(owner, std::iter::once((pane_id, &*live)), now);
    assert_eq!(
        latest,
        [S10Candidate {
            pane_id,
            state: SyncState { set: false, epoch: 2, resets: 2 },
            sentinel: false,
            prompt: true,
            admission: SyncAdmission::Closed,
        }]
    );
    assert!(frame.is_current(&app.registry.windows[&owner]));
    let records = app.frozen_s10_candidates(owner, &frame, now);
    assert_eq!(records, oracle);
    drop(live);
    // An available live parser is no more authoritative for this lease than a busy one.
    assert_eq!(app.frozen_s10_candidates(owner, &frame, now), oracle);

    // Only the renderer's presented count numbers lines. Dropping an attempt spends no watch
    // budget. Neither recording outcome settles output generations or synchronized resets.
    assert!(formatted(|| app.commit_s10_candidates(records.clone(), None)).is_empty());
    assert_eq!(app.frame_counters.as_ref().unwrap().s10_watches[&pane_id].emitted, 0);
    let text = formatted(|| app.commit_s10_candidates(records, Some(41)));
    let expected = format!(
        "WARN sonic::perf_present: perf_present kind=\"present\" arming={arming} seq=41 window=\"main\" \
         pane={pane_id} resets=1 epoch=2 set=true sentinel=true prompt=false admission=\"credit\""
    );
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.trim_end().ends_with(&expected), "{text}");
    assert_eq!(app.frame_counters.as_ref().unwrap().s10_watches[&pane_id].emitted, 1);
    let pane = app.registry.pane(pane_id).unwrap();
    assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
    assert_eq!(pane.output_generation.load(Ordering::Acquire), generation + 1);
    assert_eq!(pane.display_view().unwrap().output_generation, generation);
}

/// A history-only pin shows both marker strings, but neither belongs to the live screen.
/// A partial pin still sees a live sentinel above an absent cursor, never the hidden prompt.
#[test]
fn frozen_s10_scans_only_captured_live_rows_even_when_the_cursor_is_absent() {
    let (mut app, owner, pane_id, _) = watched_main();
    let now = crate::app::sync_clock::origin();
    let parser = Arc::clone(&app.registry.pane(pane_id).unwrap().parser);
    parser.lock().resize(40, 4);
    let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
    worker.batch(
        b"PERF_DONE 0 0\r\nperf$ \r\nhistory\r\nperf$ \r\nlive\r\nPERF_DONE 0 0\r\nnext\r\nperf$ ",
        now,
    );
    let oracle = app.s10_candidates(owner, std::iter::once((pane_id, &*parser.lock())), now);
    assert_eq!(
        oracle,
        [S10Candidate {
            pane_id,
            state: SyncState::default(),
            sentinel: true,
            prompt: true,
            admission: SyncAdmission::Closed,
        }]
    );
    for (top, sentinel, prompt) in [
        (None, true, true),
        (Some(0), false, false),
        (Some(1), false, false),
        (Some(2), true, false),
        (None, true, true),
    ] {
        app.registry.pane_mut(pane_id).unwrap().pin_viewport_top(top);
        let frame = display_frame(&app, owner);
        let entry = &frame.entries[0];
        let view = &entry.view.payload.grid;
        let grid = GridRead::Frozen(view);
        assert_eq!((grid.scrollback_len(), grid.cursor().row), (4, 3));
        assert_eq!(view.view_top_abs(), top.unwrap_or(4));
        assert_eq!(grid.row_at_abs(5).is_some(), sentinel);
        assert_eq!(grid.row_at_abs(7).is_some(), prompt);
        assert_eq!(entry.view.output_generation, 1, "repinning is not output");
        let records = app.frozen_s10_candidates(owner, &frame, now);
        assert_eq!(records, [S10Candidate { sentinel, prompt, ..oracle[0] }], "pin {top:?}");
    }
}

/// The live oracle and display reader agree at eight rows, reject nine, ignore rows below
/// the live cursor and require a column-zero prefix, not a substring elsewhere in the row.
#[test]
fn frozen_s10_matches_the_guarded_cursor_band_and_prefix_rules() {
    let (mut app, owner, pane_id, _) = watched_main();
    let now = crate::app::sync_clock::origin();
    let mut worker = app.__test_pane_worker(owner, pane_id).unwrap();
    let parser = Arc::clone(&app.registry.pane(pane_id).unwrap().parser);
    worker.batch(b"PERF_DONE 0 0 suffix\r\nXperf$ \x1b[11;1Hperf$ ", now);
    for (cursor, sentinel, prompt) in [
        (b"\x1b[9;1H".as_slice(), true, false),
        (b"\x1b[10;1H", false, false),
        (b"\x1b[11;1H", false, true),
    ] {
        worker.batch(cursor, now);
        assert!(app.registry.pane_mut(pane_id).unwrap().adopt_display_view_at(now));
        let frame = display_frame(&app, owner);
        let oracle = app.s10_candidates(owner, std::iter::once((pane_id, &*parser.lock())), now);
        assert_eq!(oracle.len(), 1);
        assert_eq!((oracle[0].sentinel, oracle[0].prompt), (sentinel, prompt));
        assert_eq!(app.frozen_s10_candidates(owner, &frame, now), oracle);
    }
}

/// A hidden tab and a split with the active pane second make watch order, visibility and
/// ownership independent. A stale sibling invalidates the whole lease, even if unwatched.
#[test]
fn frozen_s10_requires_the_exact_current_frame_and_uses_each_visible_panes_watch() {
    use crate::app::{next_pane_id, PaneState};
    use sonicterm_cfg::keymap::Direction;

    let (mut app, owner, hidden, _) = watched_main();
    let left = app.__test_seed_tab("visible");
    let right = next_pane_id();
    let parser = Parser::new_with_staging_pool(
        Grid::new(40, 12),
        None,
        Arc::clone(&app.capture_staging_pool),
    );
    let pane = PaneState::new_with_media_pool(
        Arc::new(parking_lot::Mutex::new(parser)),
        None,
        &app.inline_media_pool,
    );
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let tab = &mut window.tab_states[window.tabs.active_index()];
    assert!(tab.tree.split(left, Direction::Right, right));
    tab.active_pane = right;
    window.panes.attach_new(right, pane);
    window.reconcile_display_views();
    assert!(window.panes[&hidden].display_view().is_none());
    let now = crate::app::sync_clock::origin();
    let mut left_worker = app.__test_pane_worker(owner, left).unwrap();
    // The right watch's sentinel occurs only on the left, never on the pane it names.
    left_worker.batch(b"\x1b[?2026hLEFT_DONE\r\nRIGHT_DONE\x1b[?2026l", now);
    let mut right_worker = app.__test_pane_worker(owner, right).unwrap();
    right_worker.batch(b"left$ \r\nright$ ", now);
    for pane_id in [left, right] {
        assert!(app.registry.pane_mut(pane_id).unwrap().adopt_display_view_at(now));
    }
    let frame = display_frame(&app, owner);
    assert_eq!(frame.entries.len(), 2);
    assert_eq!(frame.entries[frame.active_pos].id, right);
    assert!(app.frozen_s10_candidates(owner, &frame, now).is_empty(), "only hidden armed");
    app.arm_s10_attribution(right, "RIGHT_DONE", "right$ ", 1).unwrap();
    app.arm_s10_attribution(left, "LEFT_DONE", "left$ ", 1).unwrap();
    let window = &app.registry.windows[&owner];
    let oracle = {
        let back = window.panes[&left].parser.lock();
        let front = window.panes[&right].parser.lock();
        app.s10_candidates(owner, [(left, &*back), (right, &*front)].into_iter(), now)
    };
    assert_eq!(
        oracle,
        [
            S10Candidate {
                pane_id: left,
                state: SyncState { set: false, epoch: 1, resets: 1 },
                sentinel: true,
                prompt: false,
                admission: SyncAdmission::Closed,
            },
            S10Candidate {
                pane_id: right,
                state: SyncState::default(),
                sentinel: false,
                prompt: true,
                admission: SyncAdmission::Closed,
            },
        ]
    );
    assert_eq!(app.frozen_s10_candidates(owner, &frame, now), oracle);
    let other = app.__test_seed_child_window(&["other"]);
    assert!(app.frozen_s10_candidates(other, &frame, now).is_empty());
    app.disarm_s10_attribution(left);
    assert_eq!(app.frozen_s10_candidates(owner, &frame, now), oracle[1..]);

    // An activation round trip invalidates the layout even with identical committed Arcs.
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.tabs.activate(0);
    window.tabs.activate(frame.tab_index);
    assert!(!frame.is_current(window));
    assert!(app.frozen_s10_candidates(owner, &frame, now).is_empty());
    let frame = display_frame(&app, owner);
    assert_eq!(app.frozen_s10_candidates(owner, &frame, now), oracle[1..]);

    // Output replaces the Arc without changing the key. A staged style write does the reverse.
    left_worker.batch(b"\r\nnew", now);
    assert!(app.registry.pane_mut(left).unwrap().adopt_display_view_at(now));
    let fresh = display_frame(&app, owner);
    let old_view = &frame.entries[0].view;
    let replacement = &fresh.entries[0].view;
    assert_eq!(old_view.key(), replacement.key());
    assert_ne!(old_view.output_generation, replacement.output_generation);
    assert!(!frame.is_current(&app.registry.windows[&owner]));
    assert!(app.frozen_s10_candidates(owner, &frame, now).is_empty());
    assert_eq!(app.frozen_s10_candidates(owner, &fresh, now), oracle[1..]);
    let pane = app.registry.pane(left).unwrap();
    pane.display_changed();
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), replacement));
    assert!(!fresh.is_current(&app.registry.windows[&owner]));
    assert!(app.frozen_s10_candidates(owner, &fresh, now).is_empty());
}

/// Count just the reader. A real armed result must allocate its returned vector, proving
/// the counter is live when the gate-off, empty and disarmed paths report no allocation.
#[test]
fn frozen_s10_without_an_armed_watch_allocates_nothing() {
    let now = crate::app::sync_clock::origin();
    for enabled in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        if enabled {
            app.force_frame_counters_on().unwrap();
        }
        assert_eq!(app.frame_counters.is_some(), enabled);
        let pane_id = app.__test_seed_tab("allocation");
        let owner = app.registry.main_window_id.unwrap();
        let frame = display_frame(&app, owner);
        let count = |app: &App| {
            let counter = CountAllocations::start();
            let records = std::hint::black_box(app.frozen_s10_candidates(owner, &frame, now));
            (records, counter.count())
        };
        assert_eq!(count(&app), (Vec::<S10Candidate>::new(), 0));
        if enabled {
            app.arm_s10_attribution(pane_id, "DONE", "perf$ ", 1).unwrap();
            let (records, allocations) = count(&app);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].pane_id, pane_id);
            assert!(allocations > 0);
            app.disarm_s10_attribution(pane_id);
            assert_eq!(count(&app), (Vec::<S10Candidate>::new(), 0));
        }
    }
}

// A matching child lease is not a main presentation, even when its pane is watched and
// frontmost. Reject it before allocating records, not just when the frame is stale.
#[test]
fn projected_s10_samples_only_the_registered_main_window() {
    let (mut app, main, pane, _) = watched_main();
    let child = app.__test_seed_child_window(&["watched child"]);
    let other = app.__test_child_active_pane(child).unwrap();
    app.arm_s10_attribution(other, "PERF_DONE 0 0", "perf$ ", 1).unwrap();
    app.__test_set_frontmost_window(Some(child));
    let now = crate::app::sync_clock::origin();
    for (owner, id) in [(main, pane), (child, other)] {
        app.__test_pane_worker(owner, id).unwrap().batch(b"PERF_DONE 0 0\r\nperf$ ", now);
        assert!(app.registry.pane_mut(id).unwrap().adopt_display_view_at(now));
    }
    let frame = display_frame(&app, main);
    let records = app.frozen_s10_candidates(main, &frame, now);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].pane_id, pane);
    assert!(records[0].sentinel && records[0].prompt);
    let frame = display_frame(&app, child);
    assert_eq!(frame.entries[frame.active_pos].id, other);
    let counter = CountAllocations::start();
    let records = app.frozen_s10_candidates(child, &frame, now);
    let allocations = counter.count();
    drop(counter);
    assert!(records.is_empty(), "child candidates: {records:?}");
    assert_eq!(allocations, 0);
}

// A headless callback can return Presented and advance the scheduler, but it has no
// renderer sequence. Neither that outcome nor a retry may spend any watch's line budget.
#[test]
fn projected_s10_headless_attempts_never_credit_a_watch() {
    use crate::app::redraw::redraw_dispatch_tests::{
        at_ms, counters_of, paced_owners, set_fake_now, test_base,
    };
    use crate::app::redraw::FrameSettlement;
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome, SkipReason, SurfaceRetryReason};

    for (case, outcome) in [
        ("main", PresentOutcome::Presented),
        ("child", PresentOutcome::Presented),
        ("rearm", PresentOutcome::Presented),
        ("stale", PresentOutcome::Presented),
        ("superseded", PresentOutcome::Presented),
        ("retry", PresentOutcome::AtlasRetry),
        ("surface", PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout)),
        ("cached", PresentOutcome::CachedReblit),
        ("skipped", PresentOutcome::Skipped(SkipReason::Unchanged)),
        ("failed", PresentOutcome::Failed(anyhow::anyhow!("presentation failed"))),
    ] {
        let base = test_base();
        let (mut app, main, child) = paced_owners(base);
        let owner = if case == "child" { child } else { main };
        let pane = app.__test_child_active_pane(owner).unwrap();
        let arming = app.arm_s10_attribution(pane, "DONE", "perf$ ", 1).unwrap();
        app.registry.windows.get_mut(&owner).unwrap().reconcile_display_views();
        app.__test_pane_worker(owner, pane).unwrap().batch(b"DONE\r\nperf$ ", base);
        assert!(app.registry.pane_mut(pane).unwrap().adopt_display_view_at(base));
        let frame = display_frame(&app, owner);
        let active = &frame.entries[frame.active_pos];
        let now = at_ms(base, 100);
        set_fake_now(now);
        assert!(app.admit_published_redraw(owner, pane, active.view.key()));
        assert!(app.registry.windows[&owner].renderer.is_none());
        if case == "stale" {
            app.registry.windows[&owner].panes[&pane].display_changed();
            assert!(!frame.is_current(&app.registry.windows[&owner]));
        }
        let expected = FrameSettlement::of(&outcome);
        let completed = at_ms(now, 7);
        let mut called = false;
        let targets = event_targets(|| {
            let returned = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |app, source| {
                        called = true;
                        assert_eq!(source.active, pane);
                        assert!(source.panes[frame.active_pos].belongs_to(active));
                        assert_eq!(
                            app.frame_counters.as_ref().unwrap().s10_watches[&pane].emitted,
                            0
                        );
                        if case == "rearm" {
                            let next = app.arm_s10_attribution(pane, "DONE", "perf$ ", 1).unwrap();
                            assert_ne!(
                                next, arming,
                                "identical marker text still starts a new watch"
                            );
                        } else if case == "superseded" {
                            app.registry.windows[&owner].panes[&pane].display_changed();
                            assert!(!frame.is_current(&app.registry.windows[&owner]));
                        }
                        set_fake_now(completed);
                        FrameOutcome { outcome, receipts: Vec::new() }
                    },
                    |_, _| panic!("no receipts"),
                )
                .unwrap();
            assert_eq!(
                returned.as_ref().map(FrameSettlement::of),
                (case != "stale").then_some(expected)
            );
        });
        assert_eq!(called, case != "stale", "{case}");
        if called {
            assert_eq!(app.registry.windows[&owner].last_render, completed, "{case}");
            assert_eq!(
                counters_of(&app, owner).presented,
                u64::from(expected == FrameSettlement::Presented)
            );
        }
        let watch = &app.frame_counters.as_ref().unwrap().s10_watches[&pane];
        assert_eq!(watch.arming != arming, case == "rearm");
        assert_eq!((watch.emitted, watch.overflowed), (0, false), "{case}");
        assert!(
            !targets.iter().any(|target| target == super::PERF_PRESENT_TARGET),
            "{case}: {targets:?}"
        );
    }
}

/// A record of pane 7 with a closed update after `resets` resets.
fn candidate(resets: u64) -> S10Candidate {
    S10Candidate {
        pane_id: 7,
        state: SyncState { set: false, epoch: resets, resets },
        sentinel: false,
        prompt: false,
        admission: SyncAdmission::Closed,
    }
}

/// A watch emits `4 × updates + 64` present lines, then exactly one overflow line naming that count,
/// then nothing.
#[test]
fn a_watch_emits_its_capacity_then_one_overflow_line() {
    let mut watch = S10Watch::new(5, "PERF_DONE 0 0", "perf$ ", 1);
    let lines: Vec<_> = (0..80).filter_map(|resets| watch.admit(&candidate(resets))).collect();
    assert_eq!(lines.len(), 69, "68 present lines and one overflow line");
    assert!(lines[..68].iter().all(|line| matches!(line, S10Line::Present { arming: 5, .. })));
    assert_eq!(lines[68], S10Line::Overflow { arming: 5, pane_id: 7, emitted: 68 });
}

/// A writer that keeps everything a subscriber formats.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("not poisoned").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Run `body` under a plain-text WARN formatter, as the run log writes lines, and return its text.
fn formatted(body: impl FnOnce()) -> String {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || writer.clone())
        .finish();
    sonicterm_logging::test_capture::with_default(subscriber, body);
    let text = String::from_utf8(captured.0.lock().expect("not poisoned").clone()).expect("UTF-8");
    text
}

/// Only a presented attempt emits: each watched pane's line names the arming, the presented sequence,
/// the guarded update identity, the markers and the admission, at WARN on `sonic::perf_present`, in
/// the form the comparison parses. An attempt that did not present emits nothing.
#[test]
fn only_a_presented_attempt_emits_its_lines() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.force_frame_counters_on().expect("no window exists yet");
    let pane_id = app.__test_seed_tab("s10");
    let arming = app.arm_s10_attribution(pane_id, "PERF_DONE 0 0", "perf$ ", 300).unwrap();
    let record = S10Candidate {
        pane_id,
        state: SyncState { set: true, epoch: 4, resets: 3 },
        sentinel: true,
        prompt: false,
        admission: SyncAdmission::Credit,
    };
    let dropped = formatted(|| app.commit_s10_candidates(vec![record], None));
    assert!(dropped.is_empty(), "a failed or retried attempt emits nothing: {dropped}");
    let text = formatted(|| app.commit_s10_candidates(vec![record], Some(41)));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    let expected = format!(
        "WARN sonic::perf_present: perf_present kind=\"present\" arming={arming} seq=41 window=\"main\" \
         pane={pane_id} resets=3 epoch=4 set=true sentinel=true prompt=false admission=\"credit\""
    );
    assert!(lines[0].ends_with(&expected), "{}", lines[0]);
}

/// A main frame samples the installed view after the sync check and commits only the
/// exact next presentation from the same renderer after settlement.
#[test]
fn the_main_redraw_records_frozen_s10_and_commits_after_settling() {
    assert!(include_str!("window_event.rs").contains("self.draw_projected("));
    let bridge = projected_method(include_str!("visible_frame.rs"), "present_projected");
    let mut rest = bridge.as_str();
    for step in [
        ".projected_sync_defers(",
        ".begin_projected_s10(",
        "render(self,source)",
        ".complete_window_redraw(",
        ".finish_projected_s10(",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("missing {step}")).1;
    }
    let commit = projected_method(include_str!("perf_present.rs"), "finish_projected_s10");
    for check in [
        "settlement!=FrameSettlement::Presented",
        "!attempt.before.sink.same_sink(&after.sink)",
        "attempt.before.sequence.checked_add(1)!=Some(after.sequence)",
        "!frame.is_current(window)",
    ] {
        assert!(commit.find(check).unwrap() < commit.find(".commit_s10_candidates(").unwrap());
    }
    assert!(commit.contains(".commit_s10_candidates(attempt.candidates,Some(after.sequence))"));
}

// Inspect one impl method in bare code with comments, literals and CRLF normalized.
fn projected_method(source: &str, name: &str) -> String {
    let (_, bare) = crate::app::source_scan_support::code_views(source);
    let signature = format!("fn {name}(");
    let (_, method) =
        bare.split_once(signature.as_str()).unwrap_or_else(|| panic!("missing {name}"));
    let (body, _) = method.split_once("\n    }\n").expect("impl method boundary");
    body.split_whitespace().collect()
}

#[cfg(test)]
#[path = "perf_present_tests_projected_tests.rs"]
pub mod projected_tests;

/// The attributes on the item whose line is `item` in `source`, in source order, each joined onto one
/// line. As in Rust, blank and comment lines between an attribute and its item are skipped, and an
/// attribute may span several lines; any other line ends the item's attributes.
fn attributes_above(source: &str, item: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    let matches: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| **line == item)
        .map(|(line_index, _)| line_index)
        .collect();
    assert_eq!(matches.len(), 1, "exactly one `{item}` line");
    let mut attributes = Vec::new();
    let mut cursor = matches[0];
    'lines: while cursor > 0 {
        cursor -= 1;
        let line = lines[cursor];
        if line.is_empty() || line.starts_with("//") {
            // When: the line is blank or a comment, Rust still applies the attributes above it.
            continue;
        }
        if !line.ends_with(']') {
            // When: the line is no attribute's end, it belongs to another item.
            break;
        }
        // An attribute may span lines: walk back to the line that opens it.
        let mut opening = cursor;
        while !lines[opening].starts_with("#[") && !lines[opening].starts_with("#![") {
            let previous = lines[opening.saturating_sub(1)];
            if opening == 0 || previous.is_empty() || previous.ends_with([';', '{', '}']) {
                // When: no opening `#[` precedes the closing `]`, the line is not an attribute.
                break 'lines;
            }
            opening -= 1;
        }
        attributes.push(lines[opening..=cursor].join(" "));
        cursor = opening;
    }
    attributes.reverse();
    attributes
}

/// Whether any attribute, outer or inner, names a `cfg` or `cfg_attr`.
fn gates(attributes: &[impl AsRef<str>]) -> bool {
    attributes.iter().any(|attribute| attribute.as_ref().contains("cfg"))
}

/// Check that the watch methods in `source` (`perf_present.rs`) are never gated: not by the file's inner
/// attributes, the impl's attributes or any attribute inside it, nor by `mod perf_present;` in
/// `mod_source` (`app/mod.rs`).
fn assert_watch_methods_ungated(source: &str, mod_source: &str) {
    // A Windows checkout may use CRLF line endings; the `\n` searches below need plain LF.
    let source = &source.replace("\r\n", "\n");
    let mod_source = &mod_source.replace("\r\n", "\n");
    let inner: Vec<&str> =
        source.lines().map(str::trim).filter(|line| line.starts_with("#![")).collect();
    assert!(!gates(&inner), "the module is gated by an inner attribute: {inner:?}");
    let impl_attributes = attributes_above(source, "impl super::App {");
    assert!(!gates(&impl_attributes), "the impl is gated: {impl_attributes:?}");
    let methods = &source[source.find("impl super::App {").expect("the App impl")..];
    // The impl ends at its first closing brace in column 0; the test module follows it.
    let methods = &methods[..methods.find("\n}\n").expect("the impl ends")];
    for name in ["pub fn arm_s10_attribution(", "pub fn disarm_s10_attribution("] {
        assert!(methods.contains(name), "{name} is defined in the impl");
    }
    assert!(!methods.contains("#[cfg"), "a method in the impl is cfg-gated");
    let module_attributes = attributes_above(mod_source, "mod perf_present;");
    assert!(!gates(&module_attributes), "the module declaration is gated: {module_attributes:?}");
}

/// The methods are ordinary doc-hidden methods, never behind a cfg or a Cargo feature, so a harness
/// overlaid on any base that has them compiles and both sides build the same feature set. Every
/// enclosing gate counts: the file's inner attributes, the impl's attributes, the methods inside it,
/// and the `mod perf_present` declaration in `app/mod.rs`.
#[test]
fn the_attribution_watch_methods_are_never_cfg_gated() {
    assert_watch_methods_ungated(
        include_str!("perf_present.rs"),
        concat!(
            include_str!("mod.rs"),
            "\n",
            include_str!("application_handler.rs"),
            "\n",
            include_str!("user_event.rs")
        ),
    );
}

/// A Windows checkout with CRLF line endings reads the same as an LF one: the check finds the impl's
/// end and the module declaration whatever the line endings, so CI on Windows runs the same check.
#[test]
fn the_gate_check_reads_a_crlf_checkout_as_an_lf_one() {
    let crlf = |source: &str| source.replace("\r\n", "\n").replace('\n', "\r\n");
    assert_watch_methods_ungated(
        &crlf(include_str!("perf_present.rs")),
        &crlf(concat!(
            include_str!("mod.rs"),
            "\n",
            include_str!("application_handler.rs"),
            "\n",
            include_str!("user_event.rs")
        )),
    );
}

/// The attribute reader sees a gate however Rust lets it be written: across a blank line, behind a
/// comment, or spread over several lines. An ungated item, and attributes that are not gates, read as
/// ungated, and a line ending in `]` that opens no attribute ends the scan.
#[test]
fn the_attribute_reader_follows_rust_attribute_placement() {
    let item = "mod perf_present;";
    let gated = [
        ("across a blank line", "#[cfg(test)]\n\nmod perf_present;\n"),
        ("over several lines", "#[cfg(\n    test\n)]\nmod perf_present;\n"),
        ("behind a comment", "#[cfg(test)]\n// the watch module\nmod perf_present;\n"),
        (
            "under another attribute",
            "#[cfg(test)]\n#[allow(\n    dead_code\n)]\nmod perf_present;\n",
        ),
    ];
    for (spelling, source) in gated {
        assert!(gates(&attributes_above(source, item)), "a gate {spelling} is seen");
    }
    let ungated = [
        "mod path_target;\nmod perf_present;\n",
        "#[doc(hidden)]\n\n#[allow(\n    dead_code\n)]\nmod perf_present;\n",
        "const ROWS: [u8; 2] = [\n    1, 2,\n]\nmod perf_present;\n",
    ];
    for source in ungated {
        assert!(!gates(&attributes_above(source, item)), "{source:?} is not gated");
    }
    assert_eq!(
        attributes_above("#[cfg(\n    test\n)]\n\nmod perf_present;\n", item),
        vec!["#[cfg( test )]".to_owned()],
        "a multiline attribute is read whole"
    );
}
