//! Regression contracts for this responsibility, sharing the existing fixture state.

use super::super::retention_tests::*;
use super::*;

/// Distinct charged classes contribute once, not once per ancestor. Synthetic reservations
/// change the pressure signal without allocating the corresponding payloads.
fn pressure_charge(
    app: &App,
    class: ResourceClass,
    bytes: usize,
) -> sonicterm_resource::Reservation {
    app.governor
        .try_reserve(app.governor.root_owner(), class, ResourceAmount { bytes, items: 1 })
        .unwrap()
}

/// Enter at the high mark, stay latched through the band and require a full interval
/// below the low mark. The fixture uses the native spare admission and real sample cadence.
#[test]
fn coordinated_reclaim_holds_regrowth_across_chatter_and_cooldown() {
    use sonicterm_gpu::recovery::RecoveryPhase;
    let mut app = app_with_private_pools();
    let base = test_base();
    app.__test_set_dispatch_clock(fake_now);
    let allowed = |app: &mut App, seconds| {
        let now = base + Duration::from_secs(seconds);
        set_fake_now(now);
        app.sample_pane_retention(now);
        app.warm_pressure_admission(1, true, RecoveryPhase::Active)
    };
    let high = crate::app::media::MAX_PROCESS_INLINE_MEDIA_BYTES;
    let low = high * 3 / 4;
    let floor = pressure_charge(&app, ResourceClass::GridHistory, low);
    let band = pressure_charge(&app, ResourceClass::PtyInput, high - low - 1);
    assert!(allowed(&mut app, 0));
    let peak = pressure_charge(&app, ResourceClass::GridVisible, 1);
    assert!(allowed(&mut app, 29), "no extra sample between maintenance passes");
    assert!(!allowed(&mut app, 30));
    drop(peak);
    assert!(!allowed(&mut app, 60), "inside the band");
    drop(band);
    assert!(!allowed(&mut app, 90), "first low sample starts cooldown");
    let rebound = pressure_charge(&app, ResourceClass::PtyOutput, 1);
    assert!(!allowed(&mut app, 120), "a rebound cancels the cooldown");
    drop(rebound);
    assert!(!allowed(&mut app, 150));
    assert!(!allowed(&mut app, 179));
    assert!(allowed(&mut app, 180));
    drop(floor);
    assert_eq!(app.__test_governor_snapshot_root().process_amount.bytes, 0);
}

/// Pressure can release rebuildable storage for covered owners. Never touch the foreground,
/// a request in flight, or live reset credits. No history or parser mutation pays for this.
#[test]
fn coordinated_reclaim_only_releases_inactive_scratch() {
    let mut app = app_with_private_pools();
    let base = test_base();
    let foreground = app.__test_seed_child_window(&["front"]);
    let covered = app.__test_seed_child_window(&["covered"]);
    let busy = app.__test_seed_child_window(&["busy"]);
    app.__test_set_frontmost_window(Some(foreground));
    for owner in [foreground, covered, busy] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.redraw.entry_home.get_or_init(Default::default);
        window.redraw.attempt_sync_resets.reserve_exact(16);
        window.redraw.observe_native_occlusion(true, base);
        window.redraw.request_in_flight = owner == busy;
        window.panes.values().next().unwrap().parser.lock().grid_mut().scroll_up(2);
    }
    let pending = app.registry.windows.get_mut(&busy).unwrap();
    pending.redraw.attempt_sync_resets.push((pending.tab_states[0].active_pane, 3));
    app.sample_pane_retention(base);
    assert!(app.registry.windows[&covered].redraw.entry_home.get().is_some());
    let _pressure = pressure_charge(
        &app,
        ResourceClass::PtyOutput,
        crate::app::media::MAX_PROCESS_INLINE_MEDIA_BYTES,
    );
    app.sample_pane_retention(base + RETENTION_SAMPLE_INTERVAL);
    for owner in [foreground, covered, busy] {
        let window = &app.registry.windows[&owner];
        assert_eq!(window.redraw.entry_home.get().is_none(), owner == covered);
        assert_eq!(window.redraw.attempt_sync_resets.capacity() == 0, owner == covered);
        let parser = window.panes.values().next().unwrap().parser.lock();
        assert_eq!(parser.grid().scrollback_len(), 2);
        assert_eq!(parser.grid().budget_trimmed_rows(), 0);
    }
    let busy = &app.registry.windows[&busy];
    assert_eq!(busy.redraw.attempt_sync_resets, [(busy.tab_states[0].active_pane, 3)]);
    assert!(busy.redraw.request_in_flight);
}

/// Moving a busy pane while two readers share displaced data must move its charge once.
/// Dropping a ledger entry is not a physical release: both the pin and its bytes survive.
#[test]
fn coordinated_reclaim_reparenting_and_ledger_only_release_preserve_in_flight_rows() {
    let mut app = app_with_private_pools();
    let pane_id = app.__test_seed_tab("move");
    let main = app.__test_main_window_id().unwrap();
    let child = app.__test_seed_child_window(&[]);
    let parser = Arc::clone(&app.registry.pane(pane_id).unwrap().parser);
    // Detaching revokes the installed seed: its slots and the blank row displaced by
    // 'x' leave together. The two later readers independently pin the row displaced by 'y'.
    let empty = sonicterm_grid::grid::ViewRetention::default().retained_amount();
    let (first, second, lease, seed_bytes, slots) = {
        let mut parser = parser.lock();
        let grid = parser.grid_mut();
        let lease = grid.view_retention();
        grid.scroll_up(1);
        grid.row_mut(0)[0].ch = 'x';
        let seed_bytes = lease.retained_amount().bytes - empty.bytes;
        let first = grid.freeze_view(None);
        let slots = grid.view_allocation_bytes(None);
        assert!(seed_bytes > slots);
        let second = grid.freeze_view(None);
        grid.row_mut(0)[0].ch = 'y';
        (first, second, lease, seed_bytes, slots)
    };
    let base = test_base();
    let pressure = pressure_charge(
        &app,
        ResourceClass::PtyInput,
        crate::app::media::MAX_PROCESS_INLINE_MEDIA_BYTES,
    );
    app.sample_pane_retention(base);
    let held = lease.retained_amount();
    let charges = app.__test_pane_charges(main, pane_id).unwrap();
    let root = app.__test_governor_snapshot_root().process_amount;
    let guard = parser.lock();
    assert!(app.__test_move_pane_between_windows(main, child, pane_id));
    assert_eq!(app.__test_pane_charges(child, pane_id), Some(charges));
    assert_eq!(app.__test_governor_snapshot_root().process_amount, root);
    drop(guard);
    assert!(app.registry.pane(pane_id).unwrap().display_view().is_none());
    let detached = ResourceAmount { bytes: held.bytes - seed_bytes, items: 0 };
    assert_eq!(lease.retained_amount(), detached);
    drop(pressure);
    assert!(app.__test_governor_snapshot_root().process_amount.bytes < root.bytes);
    assert_eq!(lease.retained_amount(), detached);
    assert_eq!(first.row_at_abs(1).unwrap()[0].ch, 'x');
    drop(first);
    let one = lease.retained_amount().bytes;
    assert_eq!(second.row_at_abs(1).unwrap()[0].ch, 'x');
    drop(second);
    assert_eq!(detached.bytes - one, slots);
    assert_eq!(one - empty.bytes, seed_bytes, "the two displaced plain rows cost the same");
    assert_eq!(lease.retained_amount(), empty);
    app.sample_pane_retention(base + RETENTION_SAMPLE_INTERVAL);
    let current = measure_pane(seeded_pane(&app, child, pane_id)).unwrap();
    assert_eq!(app.__test_pane_charge_total(child, pane_id), Some(current.total().bytes));
    assert_eq!(current.grid_history.items, 1);
    assert_eq!(parser.lock().grid().row(0)[0].ch, 'y');
}

/// At most one newly covered owner gets early reclamation per sample. No GPU is
/// attached, so only the actual scratch release can prove which owner was selected.
#[test]
fn coordinated_reclaim_bounds_early_covered_work_and_skips_busy_owners() {
    let mut app = app_with_private_pools();
    let base = test_base();
    let main_pane = app.__test_seed_tab("focused");
    let main = app.registry.main_window_id.unwrap();
    let busy = app.__test_seed_child_window(&["retry"]);
    let candidates = ["one", "two"].map(|title| app.__test_seed_child_window(&[title]));
    app.__test_set_frontmost_window(Some(main));
    for window in app.registry.windows.values_mut() {
        window.redraw.observe_native_occlusion(true, base);
        window.redraw.entry_home.get_or_init(Default::default);
    }
    app.registry.windows.get_mut(&busy).unwrap().redraw.request_in_flight = true;
    let _pressure = pressure_charge(
        &app,
        ResourceClass::GridVisible,
        crate::app::media::MAX_PROCESS_INLINE_MEDIA_BYTES,
    );
    app.sample_pane_retention(base);
    let selected = candidates
        .into_iter()
        .filter(|id| app.registry.windows[id].redraw.entry_home.get().is_none())
        .count();
    assert_eq!(selected, 1);
    for owner in [main, busy] {
        assert!(app.registry.windows[&owner].redraw.entry_home.get().is_some());
    }
    assert!(app.registry.windows[&main].panes.contains_key(&main_pane));
    assert_eq!(app.diagnostics.trim_seq, 0, "no successful device release");
}

/// The age rule: 29 s of cover is too recent, 30 s passes every rule up to the renderer, and the
/// hook's rule ignores the age entirely. A covered window with a live device is eligible.
#[test]
fn a_window_covered_for_thirty_seconds_becomes_eligible_and_not_before() {
    let base = test_base();
    let redraw = covered_since(base);
    let at = |secs| base + Duration::from_secs(secs);
    assert_eq!(
        trim_eligibility(&redraw, Some(true), at(29), TrimRule::After30s),
        Err(TrimSkip::TooRecent)
    );
    assert_eq!(trim_eligibility(&redraw, Some(true), at(30), TrimRule::After30s), Ok(()));
    assert_eq!(trim_eligibility(&redraw, Some(true), at(0), TrimRule::IgnoreAge), Ok(()));
    // Without a renderer every earlier rule passed, so the renderer is the only reason left.
    assert_eq!(
        trim_eligibility(&redraw, None, at(30), TrimRule::After30s),
        Err(TrimSkip::NoRenderer)
    );
}

/// Each exclusion is reported as its own reason, whatever the age: not covered, backend-only
/// cover, already trimmed, parked, stopped and a refusing device.
#[test]
fn every_exclusion_reports_its_own_reason() {
    let base = test_base();
    let late = base + Duration::from_secs(60);
    let check = |redraw: &WindowRedrawState, accepts| {
        trim_eligibility(redraw, accepts, late, TrimRule::After30s)
    };
    assert_eq!(check(&WindowRedrawState::default(), Some(true)), Err(TrimSkip::NotOccluded));

    // Backend-only occlusion never stamps a covered stretch.
    let mut backend = WindowRedrawState::default();
    backend.backend_occluded = true;
    assert_eq!(check(&backend, Some(true)), Err(TrimSkip::NotOccluded));

    let mut trimmed = covered_since(base);
    trimmed.trimmed = true;
    assert_eq!(check(&trimmed, Some(true)), Err(TrimSkip::AlreadyTrimmed));

    let mut parked = covered_since(base);
    parked.parked = true;
    assert_eq!(check(&parked, Some(true)), Err(TrimSkip::Parked));

    let mut stopped = covered_since(base);
    stopped.stopped_generation = Some(4);
    assert_eq!(check(&stopped, Some(true)), Err(TrimSkip::DeviceUnavailable));

    assert_eq!(check(&covered_since(base), Some(false)), Err(TrimSkip::DeviceUnavailable));
}

/// A repeated cover keeps the first stamp, so a second event cannot delay the trim; returning to
/// view clears the stamp, the trimmed mark and the released figure, so a later stretch starts over.
#[test]
fn the_covered_stretch_starts_once_and_ends_on_visibility() {
    let base = test_base();
    let mut redraw = covered_since(base);
    redraw.observe_native_occlusion(true, base + Duration::from_secs(20));
    assert_eq!(redraw.occluded_since, Some(base));

    redraw.trimmed = true;
    redraw.trim_released_requested_bytes = 4_096;
    assert!(redraw.observe_native_occlusion(false, base + Duration::from_secs(40)));
    assert_eq!(
        (redraw.occluded_since, redraw.trimmed, redraw.trim_released_requested_bytes),
        (None, false, 0)
    );
}

/// The retention pass reaches the scheduler with no `memory` subscriber installed. A window covered
/// through the App's own occlusion path, on the fake dispatch clock, is too recent at 29 s, passes
/// every rule but the absent renderer at the first pass after 30 s, and a window covered for 20 s
/// then shown again is never reached.
#[test]
fn the_retention_pass_schedules_the_trim_after_thirty_seconds_of_cover() {
    let base = test_base();
    set_fake_now(base);
    let mut app = app_with_private_pools();
    app.__test_set_dispatch_clock(fake_now);
    app.__test_seed_tab("covered");
    let main = app.registry.main_window_id.expect("the seeded main window");
    let child = app.__test_seed_child_window(&["shown again"]);
    app.handle_window_occlusion(main, true);
    app.handle_window_occlusion(child, true);
    set_fake_now(base + Duration::from_secs(20));
    app.handle_window_occlusion(child, false);

    let pass = |app: &mut App, secs: u64| {
        app.testing.test_scheduler_trims.clear();
        app.diagnostics.last_retention_sample = None;
        // The return value reports only the debug walk, which no subscriber here enables; the
        // recorded decisions are what show the pass reached the scheduler.
        app.sample_pane_retention(base + Duration::from_secs(secs));
        let mut decisions = app.testing.test_scheduler_trims.clone();
        decisions.sort_by_key(|(window_id, _)| *window_id != main);
        decisions
    };
    assert_eq!(
        pass(&mut app, 29),
        [
            (main, TrimDecision::Skipped(TrimSkip::TooRecent)),
            (child, TrimDecision::Skipped(TrimSkip::NotOccluded)),
        ]
    );
    assert_eq!(
        pass(&mut app, 30),
        [
            (main, TrimDecision::Skipped(TrimSkip::NoRenderer)),
            (child, TrimDecision::Skipped(TrimSkip::NotOccluded)),
        ]
    );
    assert_eq!(app.diagnostics.trim_seq, 0, "nothing was released without a renderer");
}

/// Both maintenance walks must visit live owners without allocating a list of window IDs.
/// Headless windows let eligible trims reach the renderer check without GPU work or a wake.
#[test]
fn trim_schedulers_allocate_no_temporary_window_ids() {
    use crate::app::window_state::window_redraw_requests;
    use crate::lib_tests::CountAllocations;

    let mut app = app_with_private_pools();
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.expect("seeded main");
    let mut ids = vec![main];
    ids.extend((1..32).map(|_| app.__test_seed_child_window(&["child"])));
    app.reconcile_pane_owners();
    let covered_reasons = [
        TrimSkip::NoRenderer,
        TrimSkip::TooRecent,
        TrimSkip::Parked,
        TrimSkip::DeviceUnavailable,
        TrimSkip::AlreadyTrimmed,
    ];
    let visible = &ids[covered_reasons.len()..];
    let frontmost = visible[0];
    // Four other visible windows each fail just one idle condition.
    let due = &visible[5..];
    assert!(!due.is_empty());
    app.__test_set_frontmost_window(Some(frontmost));
    let base = test_base();
    let now = base + IDLE_FRAME_TRIM_AFTER;
    let mut expected = Vec::new();
    for (index, &window_id) in ids.iter().enumerate() {
        let reason = covered_reasons.get(index).copied().unwrap_or(TrimSkip::NotOccluded);
        let window = app.registry.windows.get_mut(&window_id).expect("seeded window");
        let redraw = &mut window.redraw;
        redraw.last_present = Some(base);
        if reason != TrimSkip::NotOccluded {
            let since = if reason == TrimSkip::TooRecent { now } else { base };
            redraw.observe_native_occlusion(true, since);
            redraw.parked = reason == TrimSkip::Parked;
            redraw.stopped_generation = (reason == TrimSkip::DeviceUnavailable).then_some(4);
            redraw.trimmed = reason == TrimSkip::AlreadyTrimmed;
        } else if window_id == visible[1] {
            redraw.focus_changed_at = Some(now);
        } else if window_id == visible[2] {
            redraw.last_present = Some(now);
        } else if window_id == visible[3] {
            redraw.last_present = None;
        } else if window_id == visible[4] {
            redraw.request_in_flight = true;
        }
        expected.push((window_id, TrimDecision::Skipped(reason)));
        // Check the fixture independently of which owners the scheduler actually selects.
        let facts = IdleFrameFacts {
            quiescent: window.image_atlas_release_collectable(),
            frontmost: window_id == frontmost,
            warm: false,
            last_present: window.redraw.last_present,
            focus_changed_at: window.redraw.focus_changed_at,
        };
        assert_eq!(idle_frame_trim_due(facts, now), due.contains(&window_id), "{window_id:?}");
    }

    // A skipped pass must preserve an existing sample and trim receipt, not reset them.
    app.diagnostics.last_retention_sample = Some(base);
    app.diagnostics.trim_seq = 7;
    app.diagnostics.last_trim_source = Some(TrimSource::Hook);
    app.testing.test_scheduler_trims.reserve(ids.len());
    app.testing.test_idle_trim_due = Some(Vec::with_capacity(ids.len()));
    let owners = |app: &App| {
        ids.iter()
            .map(|&window_id| {
                let window = &app.registry.windows[&window_id];
                assert_eq!(window.panes.len(), 1);
                let pane_id = *window.panes.keys().next().expect("seeded pane");
                let redraw = &window.redraw;
                (
                    app.__test_window_owner(window_id).expect("window owner"),
                    pane_id,
                    app.__test_pane_owner(window_id, pane_id).expect("pane owner"),
                    redraw.snapshot(),
                    redraw.has_pending(),
                    redraw.request_in_flight,
                    redraw.deferred,
                    redraw.trimmed,
                    redraw.trim_released_requested_bytes,
                )
            })
            .collect::<Vec<_>>()
    };
    let before = owners(&app);
    let requests = window_redraw_requests();
    let measure = |app: &mut App, schedule: fn(&mut App, Instant)| {
        app.testing.test_scheduler_trims.clear();
        app.testing.test_idle_trim_due.as_mut().expect("idle recorder").clear();
        // Count a real ID copy separately, so an inactive allocator cannot satisfy the budget.
        {
            let control = CountAllocations::start();
            let copied =
                std::hint::black_box(app.registry.windows.keys().copied().collect::<Vec<_>>());
            assert!(control.count() > 0);
            assert_eq!(copied.len(), ids.len());
        }
        let allocations = {
            let counter = CountAllocations::start();
            schedule(app, now);
            counter.count()
        };
        assert_eq!(app.registry.main_window_id, Some(main));
        assert_eq!(app.registry.frontmost_window, Some(frontmost));
        assert_eq!(app.registry.windows.len(), ids.len());
        assert_eq!(owners(app), before);
        assert_eq!(window_redraw_requests(), requests);
        assert_eq!(app.diagnostics.last_retention_sample, Some(base));
        assert_eq!(app.diagnostics.trim_seq, 7);
        assert_eq!(app.diagnostics.last_trim_source, Some(TrimSource::Hook));
        allocations
    };
    let covered = measure(&mut app, App::trim_covered_renderers);
    let decisions = &app.testing.test_scheduler_trims;
    assert_eq!(decisions.len(), expected.len());
    for decision in expected {
        assert!(decisions.contains(&decision), "missing {decision:?}");
    }
    assert!(app.testing.test_idle_trim_due.as_ref().expect("idle recorder").is_empty());
    let idle = measure(&mut app, App::trim_idle_background_frames);
    assert!(app.testing.test_scheduler_trims.is_empty());
    let selected = app.testing.test_idle_trim_due.as_ref().expect("idle recorder");
    assert_eq!(selected.len(), due.len(), "idle owners: {selected:?}");
    for window_id in due {
        assert!(selected.contains(window_id), "missing idle owner {window_id:?}");
    }
    assert_eq!((covered, idle), (0, 0), "allocations (covered, idle)");
}

/// The hook and the scheduler share one body: the hook applies every rule but the age, reports each
/// exclusion as `Skipped` and releases nothing, and runs no retention pass, so the sample clock and
/// every window's panes are exactly as they were.
#[test]
fn the_trim_hook_shares_the_scheduler_rules_and_runs_no_retention_pass() {
    let base = test_base();
    set_fake_now(base);
    let mut app = app_with_private_pools();
    app.__test_set_dispatch_clock(fake_now);
    app.__test_seed_tab("covered");
    let main = app.registry.main_window_id.expect("the seeded main window");
    let sampled_at = base - Duration::from_secs(5);
    app.diagnostics.last_retention_sample = Some(sampled_at);
    let panes_before: Vec<u64> = app.registry.windows[&main].panes.keys().copied().collect();

    assert_eq!(app.__trim_covered_now(main), TrimDecision::Skipped(TrimSkip::NotOccluded));
    assert_eq!(
        app.__trim_covered_now(WindowId::from(7)),
        TrimDecision::Skipped(TrimSkip::NoWindow)
    );
    app.handle_window_occlusion(main, true);
    // Covered this instant: the hook ignores the age, so only the absent renderer remains.
    assert_eq!(app.__trim_covered_now(main), TrimDecision::Skipped(TrimSkip::NoRenderer));
    app.registry.windows.get_mut(&main).expect("main").redraw.trimmed = true;
    assert_eq!(app.__trim_covered_now(main), TrimDecision::Skipped(TrimSkip::AlreadyTrimmed));

    assert_eq!(app.diagnostics.trim_seq, 0);
    assert_eq!(app.diagnostics.last_trim_source, None);
    assert!(app.testing.test_scheduler_trims.is_empty(), "the hook is not the scheduler");
    assert_eq!(app.diagnostics.last_retention_sample, Some(sampled_at), "no retention pass ran");
    let panes_after: Vec<u64> = app.registry.windows[&main].panes.keys().copied().collect();
    assert_eq!(panes_after, panes_before);
    assert_eq!(app.registry.windows.len(), 1, "no window was created or removed");
}

/// A quiescent background window that presented 60 s ago and has not changed focus since is due;
/// 1 s earlier on either clock is not.
#[test]
fn an_idle_background_window_is_due_after_sixty_seconds() {
    let base = test_base();
    let idle = IdleFrameFacts {
        quiescent: true,
        frontmost: false,
        warm: false,
        last_present: Some(base),
        focus_changed_at: Some(base),
    };
    let at = |secs| base + Duration::from_secs(secs);
    assert!(idle_frame_trim_due(idle, at(60)));
    assert!(!idle_frame_trim_due(idle, at(59)), "presented and blurred 59 s ago");
    let recent_focus = IdleFrameFacts { focus_changed_at: Some(at(30)), ..idle };
    assert!(!idle_frame_trim_due(recent_focus, at(60)), "focus changed 30 s ago");
    assert!(idle_frame_trim_due(recent_focus, at(90)));
    let never_focused = IdleFrameFacts { focus_changed_at: None, ..idle };
    assert!(idle_frame_trim_due(never_focused, at(60)), "no focus edge to wait for");
}

/// Each exclusion keeps the texture whatever the age: a window that is not quiescent (hidden,
/// covered, parked, stopped, deferred, in flight or with a pending cause), the frontmost window, a
/// warm spare, and one that has never presented.
#[test]
fn every_idle_trim_exclusion_keeps_the_texture() {
    let base = test_base();
    let late = base + Duration::from_secs(600);
    let idle = IdleFrameFacts {
        quiescent: true,
        frontmost: false,
        warm: false,
        last_present: Some(base),
        focus_changed_at: None,
    };
    for (name, facts) in [
        ("busy", IdleFrameFacts { quiescent: false, ..idle }),
        ("frontmost", IdleFrameFacts { frontmost: true, ..idle }),
        ("warm", IdleFrameFacts { warm: true, ..idle }),
        ("never presented", IdleFrameFacts { last_present: None, ..idle }),
    ] {
        assert!(!idle_frame_trim_due(facts, late), "{name}");
    }
}

/// A native focus edge, gained or lost, stamps the window's focus clock at the dispatch clock, so
/// the idle trim's wait restarts on it.
#[test]
fn a_focus_edge_stamps_the_window_at_the_dispatch_clock() {
    let base = test_base();
    set_fake_now(base);
    let mut app = app_with_private_pools();
    app.__test_set_dispatch_clock(fake_now);
    let child = app.__test_seed_child_window(&["background"]);
    assert_eq!(app.registry.windows[&child].redraw.focus_changed_at, None);
    app.handle_window_focus_changed(child, true);
    assert_eq!(app.registry.windows[&child].redraw.focus_changed_at, Some(base));
    set_fake_now(base + Duration::from_secs(5));
    app.handle_window_focus_changed(child, false);
    assert_eq!(
        app.registry.windows[&child].redraw.focus_changed_at,
        Some(base + Duration::from_secs(5))
    );
}

/// Warm spares need a native window and renderer. Pin their exclusion and the single successful
/// trim writer here; headless decisions alone cannot show which body a live renderer reaches.
#[test]
fn trim_schedulers_exclude_warm_windows_and_share_the_covered_trim_writer() {
    let trim = include_str!("retention_trim.rs").replace("\r\n", "\n");
    let method = |signature: &str| {
        let (_, body) = trim.split_once(signature).expect(signature);
        body.split_once("\n    }\n").expect("method end").0
    };
    let shared = method("fn trim_window_if_eligible(");
    let covered = method("fn trim_covered_renderers(");
    let hook = method("fn __trim_covered_now(");
    let idle = method("fn trim_idle_background_frames(");
    for (caller, rule) in [(covered, "TrimRule::After30s"), (hook, "TrimRule::IgnoreAge")] {
        assert_eq!(caller.matches("trim_window_if_eligible(").count(), 1);
        assert!(caller.contains(rule), "{rule}");
    }
    assert_eq!(trim.matches("fn trim_window_if_eligible(").count(), 1);
    // A walk borrowing the live windows can query the disjoint pool directly instead of the App.
    let checks_pool = |code: &str| {
        code.contains("self.is_warm_window_id(window_id)")
            || (code.contains("warm_window_pool") && code.contains("warm.window.id() == window_id"))
    };
    let skip = shared.find("return TrimDecision::Skipped(TrimSkip::Warm)").expect("spare skipped");
    assert!(checks_pool(&shared[..skip]) || (checks_pool(covered) && checks_pool(hook)));
    let device = shared.find("renderer.device_accepts_gpu_work()").expect("device guard");
    let release = shared.find("renderer.trim_for_occlusion()").expect("covered release");
    let refused = shared.find("if report.refused").expect("device refusal");
    assert!(skip < device && device < release && release < refused);
    assert_eq!(trim.matches(".trim_for_occlusion()").count(), 1);
    assert_eq!(trim.matches(".trim_seq +=").count(), 1);
    assert_eq!(trim.matches(".last_trim_source =").count(), 1);
    assert!(shared[refused..].contains(".trim_seq += 1;"));
    assert!(shared[refused..].contains(".last_trim_source = Some(rule.source());"));

    let facts = idle.find("let facts = IdleFrameFacts {").expect("idle inputs");
    assert!(checks_pool(&idle[..facts]), "idle warm check");
    let guard = idle.find("if !idle_frame_trim_due(facts, now)").expect("idle guard");
    let renderer = idle.find("window.renderer.as_mut()").expect("idle renderer");
    let release = idle.find("renderer.trim_idle_frame_texture()").expect("idle release");
    assert!(facts < guard && guard < renderer && renderer < release);
    assert!(idle[facts..guard].lines().any(|line| line.trim() == "warm,"));
    assert!(idle[guard..renderer].contains("continue;"));
    assert_eq!(trim.matches(".trim_idle_frame_texture()").count(), 1);
}

/// The retention pass runs the idle background trim right after the covered trim, both above the
/// logging gate, and the idle trim reads the shared quiescence rule rather than its own.
#[test]
fn the_retention_pass_runs_the_idle_trim_after_the_covered_trim() {
    let retention = include_str!("retention.rs");
    let covered = retention.find("self.trim_covered_renderers(now);").expect("covered trim");
    let idle = retention.find("self.trim_idle_background_frames(now);").expect("idle trim");
    assert!(covered < idle, "the covered trim runs first");
    let trim = include_str!("retention_trim.rs");
    let body = trim.split_once("fn trim_idle_background_frames(").expect("the idle trim").1;
    assert!(body.contains("window.image_atlas_release_collectable()"), "shared quiescence rule");
    assert!(body.contains("renderer.trim_idle_frame_texture()"), "the texture-only trim");
}
