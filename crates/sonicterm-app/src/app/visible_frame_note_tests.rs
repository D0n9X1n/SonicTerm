//! Pins a collection's note: its parser wait, and for a miss the disjoint kind (parser, budget
//! expired before the probe, images) and the visible-pane index it happened on, as the window's
//! counters receive them.

use super::visible_frame_tests::*;
use super::*;

/// The fixture's sources as a counting App collects them: only then is a note measured.
fn counting(app: &mut App, window: WindowId) -> VisibleFrameSources {
    let mut counted = sources(app, window, false).ok().unwrap();
    counted.counted = Some(Arc::new(crate::app::guard_custody::CustodyTotals::default()));
    counted
}

/// A child fixture already has a main window. Give a main fixture a child to catch cross-credit.
fn count_display_captures(app: &mut App, owner: WindowId) -> WindowId {
    let main = app.registry.main_window_id.unwrap();
    let peer = if owner == main { app.__test_seed_child_window(&["peer"]) } else { main };
    assert_ne!(owner, peer);
    let mut counters = crate::app::frame_counters::AppFrameCounters::new();
    for (id, window) in app.registry.windows.iter_mut() {
        window.redraw.frame_counters = Some(counters.window_counters(*id == main));
    }
    app.frame_counters = Some(counters);
    peer
}

/// A lease lookup is neither a renderer attempt nor a guarded collection, even when pending.
fn check_display_counts(
    app: &App,
    owner: WindowId,
    peer: WindowId,
    collections: u64,
    pending: u64,
) {
    let snapshot = app.frame_counters_snapshot().expect("counters enabled");
    assert_eq!(snapshot.app.count("ui_parser_locks"), Some(0));
    assert_eq!(snapshot.app.histogram_count("ui_parser_wait"), Some(0));
    assert_eq!(snapshot.app.count("ui_guard_custodies"), Some(0));
    assert!(snapshot.windows.len() >= 2);
    for expected in [owner, peer] {
        assert!(snapshot.windows.iter().any(|(id, _)| *id == expected));
    }
    for (id, record) in snapshot.windows {
        let expected = if id == owner { (collections, pending) } else { (0, 0) };
        assert_eq!(record.count("snapshot_collections"), Some(expected.0));
        assert_eq!(record.count("snapshot_pending"), Some(expected.1));
        assert_eq!(record.histogram_count("parser_lock_wait"), Some(0));
        for name in [
            "attempts",
            "contention_parser",
            "contention_images",
            "contention_budget_expired",
            "miss_pane_0",
            "miss_pane_1",
            "miss_pane_2",
            "miss_pane_3_plus",
            "defer_contention",
            "contention_retry_armed",
        ] {
            assert_eq!(record.count(name), Some(0), "{name}");
        }
        let window = &app.registry.windows[&id];
        assert!(window.redraw.attempt_started.is_none());
        assert!(window.retry_not_before.is_none());
    }
}

/// A split counts once even with both producers busy. Bound the test in a subprocess so a
/// blocking lock regression fails instead of hanging the suite on a guard held by this thread.
#[cfg(any(windows, unix))]
#[test]
fn projected_collection_counts_complete_and_pending_leases_per_owner() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        let (mut app, owner, back, front, _) = fixture(child, false);
        let peer = count_display_captures(&mut app, owner);
        let outer = Rect::new(0.0, 0.0, 400.0, 120.0);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.reconcile_display_views();
        let committed = Arc::clone(window.panes[&back].display_view().unwrap());
        let parsers = [back, front].map(|id| Arc::clone(&window.panes[&id].parser));
        let images = [back, front].map(|id| Arc::clone(&window.panes[&id].inline_images));
        // Lock order: both parsers in layout order before either image store, through all three captures.
        let live = parsers.each_ref().map(|parser| parser.lock());
        let media = images.each_ref().map(|store| store.lock());
        let scope = app.frame_dispatch_scope();
        let frame = app.capture_display_frame(owner, outer).unwrap().expect("compatible split");
        assert_eq!(frame.entries.len(), 2);
        assert!(Arc::ptr_eq(&frame.entries[0].view, &committed));
        assert_eq!(frame.entries[frame.active_pos].id, front);
        drop(scope);
        check_display_counts(&app, owner, peer, 1, 0);

        app.registry.windows[&owner].panes[&front].display_changed();
        let scope = app.frame_dispatch_scope();
        assert!(app.capture_display_frame(owner, outer).unwrap().is_none());
        drop(scope);
        check_display_counts(&app, owner, peer, 2, 1);

        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.panes.get_mut(&front).unwrap().hide_display();
        let scope = app.frame_dispatch_scope();
        assert!(app.capture_display_frame(owner, outer).unwrap().is_none());
        drop(scope);
        drop(media);
        drop(live);
        check_display_counts(&app, owner, peer, 3, 2);
    }
}

/// The missing owner, broken hidden leaf under zoom and closing tab all fail before acquisition.
#[test]
fn projected_collection_excludes_missing_and_invalid_layouts() {
    for child in [false, true] {
        let (mut app, owner, back, _, _) = fixture(child, true);
        let outer = Rect::new(0.0, 0.0, 400.0, 120.0);
        let peer = count_display_captures(&mut app, owner);
        let scope = app.frame_dispatch_scope();
        let absent = WindowId::from(987654321_u64);
        assert!(!app.registry.windows.contains_key(&absent));
        assert_eq!(
            app.capture_display_frame(absent, outer).err(),
            Some(FrameUnavailable::NoLayout)
        );
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let _removed = window.panes.remove_for_test(&back).unwrap();
        assert_eq!(
            app.capture_display_frame(owner, outer).err(),
            Some(FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingPane(back)))
        );
        app.registry.windows.get_mut(&owner).unwrap().tabs = Default::default();
        assert_eq!(app.capture_display_frame(owner, outer).err(), Some(FrameUnavailable::NoLayout));
        drop(scope);
        check_display_counts(&app, owner, peer, 0, 0);
    }
}

/// Neither a successful capture nor a pending one may turn on accounting for an uncounted App.
#[test]
fn projected_collection_leaves_disabled_counters_absent() {
    for child in [false, true] {
        let (mut app, owner, _, front, _) = fixture(child, false);
        let outer = Rect::new(0.0, 0.0, 400.0, 120.0);
        app.frame_counters = None;
        for window in app.registry.windows.values_mut() {
            window.redraw.frame_counters = None;
        }
        app.registry.windows.get_mut(&owner).unwrap().reconcile_display_views();
        for pending in [false, true] {
            if pending {
                app.registry.windows[&owner].panes[&front].display_changed();
            }
            assert_eq!(app.capture_display_frame(owner, outer).unwrap().is_none(), pending);
            assert!(app.frame_counters.is_none());
            assert!(app
                .registry
                .windows
                .values()
                .all(|window| window.redraw.frame_counters.is_none()));
        }
    }
}

/// A collection that takes both parsers notes its wait and no miss.
#[test]
fn a_held_collection_notes_its_parser_wait_and_no_miss() {
    let (mut app, window, left, right, _inactive) = fixture(false, false);
    let sources = counting(&mut app, window);
    let acquire = ScriptedAcquire::new(&[
        (left, ScriptedOutcome::BusyThenFree { wait: Duration::from_micros(300) }),
        (right, ScriptedOutcome::Free),
    ]);
    assert!(sources.try_collect_with(&acquire, Duration::from_micros(2_000), || {}).is_ok());
    assert_eq!(sources.take_note(), Some(CollectionNote { parser_wait_us: 300, miss: None }));
    assert_eq!(sources.take_note(), None, "a note is taken once");
}

/// A pane probed and still busy at the deadline is a parser miss at its own index.
#[test]
fn a_busy_parser_is_a_parser_miss_at_its_pane_index() {
    let (mut app, window, left, right, _inactive) = fixture(false, false);
    let sources = counting(&mut app, window);
    let budget = Duration::from_micros(2_000);
    let acquire = ScriptedAcquire::new(&[
        (left, ScriptedOutcome::Free),
        (right, ScriptedOutcome::BusyThroughout { wait: budget }),
    ]);
    assert!(sources.try_collect_with(&acquire, budget, || {}).is_err());
    let note = sources.take_note().expect("a miss is noted");
    assert_eq!(note.miss, Some((1, MissKind::Parser)));
    assert_eq!(note.parser_wait_us, 2_000);
}

/// A pane reached only after time ran out between panes, as preemption does, is a budget
/// expiry at its own index; a zero budget expires before the first pane.
#[test]
fn a_pane_the_deadline_left_no_time_for_is_a_budget_expiry_at_its_index() {
    let (mut app, window, left, right, _inactive) = fixture(false, false);
    let sources = counting(&mut app, window);
    // Each clock read advances 1 us. Reads: start 1 (deadline 4), left's checks 2 and 3, so the
    // left pane is taken; the right pane's first read is 4, the deadline, so it is never offered time.
    let preempted =
        ScriptedAcquire::new(&[(left, ScriptedOutcome::Free), (right, ScriptedOutcome::Free)]);
    preempted.tick_per_read.set(Duration::from_micros(1));
    assert!(sources.try_collect_with(&preempted, Duration::from_micros(3), || {}).is_err());
    assert_eq!(sources.take_note().unwrap().miss, Some((1, MissKind::BudgetExpired)));
    assert!(
        !preempted.calls.borrow().contains(&AcquireCall::Probe(right)),
        "an expired pane is never probed"
    );
    let expired =
        ScriptedAcquire::new(&[(left, ScriptedOutcome::Free), (right, ScriptedOutcome::Free)]);
    assert!(sources.try_collect_with(&expired, Duration::ZERO, || {}).is_err());
    assert_eq!(sources.take_note().unwrap().miss, Some((0, MissKind::BudgetExpired)));
    // A separate classifier read would disagree here: with a 1 us tick and a 1 us budget the start
    // reads 1 (deadline 2), and the acquisition's own first read is 2, so the first pane is never
    // probed; an earlier extra read at 2 would have moved that to 3 yet still blamed the parser.
    let ticking =
        ScriptedAcquire::new(&[(left, ScriptedOutcome::Free), (right, ScriptedOutcome::Free)]);
    ticking.tick_per_read.set(Duration::from_micros(1));
    assert!(sources.try_collect_with(&ticking, Duration::from_micros(1), || {}).is_err());
    assert_eq!(sources.take_note().unwrap().miss, Some((0, MissKind::BudgetExpired)));
    assert!(ticking.calls.borrow().is_empty(), "the expired pane was never probed");
}

/// A guard that arrives at the deadline is dropped as the pane's parser miss, not an expiry: the
/// pane was offered time.
#[test]
fn a_late_guard_is_a_parser_miss_not_an_expiry() {
    let (mut app, window, left, right, _inactive) = fixture(false, false);
    let sources = counting(&mut app, window);
    let budget = Duration::from_micros(2_000);
    let late = ScriptedAcquire::new(&[
        (left, ScriptedOutcome::FreeLate { late: budget }),
        (right, ScriptedOutcome::Free),
    ]);
    assert!(sources.try_collect_with(&late, budget, || {}).is_err());
    assert_eq!(sources.take_note().unwrap().miss, Some((0, MissKind::Parser)));
}

/// With every parser held, a busy image store is an image miss at its pane's index.
#[test]
fn a_busy_image_store_is_an_image_miss_at_its_pane_index() {
    let (mut app, window, left, right, _inactive) = fixture(false, false);
    let sources = counting(&mut app, window);
    let images = std::sync::Arc::clone(&app.registry.windows[&window].panes[&right].inline_images);
    let held = images.lock();
    let acquire =
        ScriptedAcquire::new(&[(left, ScriptedOutcome::Free), (right, ScriptedOutcome::Free)]);
    assert!(sources.try_collect_with(&acquire, Duration::from_micros(2_000), || {}).is_err());
    drop(held);
    assert_eq!(sources.take_note().unwrap().miss, Some((1, MissKind::Images)));
}

/// A window's counters take each kind into its own count and the index into its slot, so the
/// three kinds sum to the failed collections, the per-1,000 denominator being the attempts.
#[test]
fn window_counters_attribute_each_kind_and_index() {
    let mut counters = crate::app::frame_counters::WindowFrameCounters::default();
    let misses = [
        Some((0, MissKind::Parser)),
        Some((1, MissKind::BudgetExpired)),
        Some((3, MissKind::BudgetExpired)),
        Some((5, MissKind::Images)),
        None,
    ];
    for (wait_us, miss) in [10, 20, 30, 40, 50].into_iter().zip(misses) {
        counters.note_collection(wait_us, miss);
    }
    let kinds = (
        counters.contention_parser,
        counters.contention_budget_expired,
        counters.contention_images,
    );
    assert_eq!(kinds, (1, 2, 1));
    assert_eq!(counters.miss_pane, [1, 1, 0, 2], "index 3 and 5 share the last slot");
    assert_eq!(counters.parser_lock_wait.count(), 5, "every collection records its wait");
    assert_eq!(counters.parser_lock_wait.sum_us(), 150);
    let record = counters.record(None, 0);
    for (name, value) in [
        ("contention_budget_expired", 2),
        ("miss_pane_0", 1),
        ("miss_pane_1", 1),
        ("miss_pane_2", 0),
        ("miss_pane_3_plus", 2),
    ] {
        assert_eq!(record.count(name), Some(value), "{name}");
    }
}

/// Both redraw paths, main and child, take each collection's note into the window's counters right
/// Every native draw counts its immutable collection, including pending seeds. Only a
/// failed store probe adds an image miss, never a parser sample.
#[test]
fn both_redraw_paths_record_every_snapshot_collection() {
    for source in [include_str!("window_event.rs"), include_str!("child_window_redraw.rs")] {
        assert_eq!(source.matches("self.draw_projected(").count(), 1);
        assert!(!source.contains("note_collection("));
    }
    let projection = include_str!("frame_projection.rs");
    assert_eq!(projection.matches(".capture_display_frame(").count(), 1);
    assert_eq!(projection.matches("counters.snapshot_image_misses += 1").count(), 1);
    assert!(!projection.contains("parser_wait_us"));
    let bridge = include_str!("visible_frame.rs");
    assert_eq!(bridge.matches("counters.snapshot_collections += 1").count(), 1);
    assert!(bridge.contains("counters.snapshot_pending += u64::from(frame.is_none())"));
}

/// A collection in an App that does not count reads the clock only for its deadline: no extra
/// read for a parser wait and no note, hit or miss.
#[test]
fn a_counters_off_collection_measures_nothing_extra() {
    let (mut app, window, left, right, _inactive) = fixture(false, false);
    let plain = sources(&mut app, window, false).ok().unwrap();
    let counted = counting(&mut app, window);
    let reads = |sources: &VisibleFrameSources| {
        let acquire =
            ScriptedAcquire::new(&[(left, ScriptedOutcome::Free), (right, ScriptedOutcome::Free)]);
        acquire.tick_per_read.set(Duration::from_nanos(1));
        let start = acquire.now();
        assert!(sources.try_collect_with(&acquire, Duration::from_millis(2), || {}).is_ok());
        acquire.now().duration_since(start).as_nanos() - 1
    };
    let (plain_reads, counted_reads) = (reads(&plain), reads(&counted));
    assert_eq!(plain.take_note(), None, "no note without counters");
    assert!(counted.take_note().is_some());
    // The deadline needs one read to start, then before and after each pane's probe; a counting
    // collection adds exactly its one parser-wait read.
    assert_eq!(plain_reads, 1 + 2 * 2);
    assert_eq!(counted_reads, plain_reads + 1);
}
