//! Regression contracts for this responsibility, sharing the existing fixture state.

use super::super::event_loop_tests::*;
use super::*;

// Follow actual owner deadlines for a fixed interval. Do not inject ticks at the
// display rate: a parked window has no such ticks. Count a sibling's genuine wake
// separately from the owner's deadlines and from process maintenance.
fn projected_idle_interval(app: &mut App, owner: WindowId, peer: WindowId, start: Instant) {
    use crate::app::{
        redraw::{redraw_dispatch_tests::set_fake_now, DueCause},
        window_state::window_redraw_requests_for as asks,
    };
    use winit::event::StartCause;
    let until = start + Duration::from_secs(60);
    let prior = [owner, peer].map(|id| asks(&app.registry.windows[&id]));
    let wakes = app.frame_counters.as_ref().unwrap().wake_resume_time;
    let mut now = start;
    let mut timers = [0usize; 2];
    let mut owner_wakes = 0;
    loop {
        app.redraw_due = app.refresh_frame_due_work_at(now);
        let Some(next) = app
            .redraw_due
            .iter()
            .map(|work| work.deadline)
            .min()
            .filter(|deadline| *deadline <= until)
        else {
            break;
        };
        assert!(next > now, "stale timer at {now:?}: {:?}", app.redraw_due);
        let mut wakes_owner = false;
        for work in app.redraw_due.iter().filter(|work| work.deadline == next) {
            if let Some(id) = work.owner {
                assert_eq!(work.cause, DueCause::Scrollbar);
                assert!(id == owner || id == peer);
                timers[usize::from(id == peer)] += 1;
                wakes_owner |= id == owner;
            }
        }
        owner_wakes += usize::from(wakes_owner);
        let wake = StartCause::ResumeTimeReached { start: now, requested_resume: next };
        set_fake_now(next);
        app.note_frame_wake(&wake);
        app.service_resume_time(&wake);
        now = next;
    }
    set_fake_now(until);
    let requests = [owner, peer].map(|id| asks(&app.registry.windows[&id]));
    let requests = [requests[0] - prior[0], requests[1] - prior[1]];
    let total_wakes = app.frame_counters.as_ref().unwrap().wake_resume_time - wakes;
    eprintln!("projected_idle 60s owner={owner:?} owner/peer timers={timers:?} requests={requests:?} owner wakes={owner_wakes} total timer wakes={total_wakes}");
    assert!(total_wakes >= 1, "visible peer must wake for its scrollbar");
    assert_eq!((timers, requests, owner_wakes), ([0, 1], [0, 1], 0));
}

// A real publication and a full active receipt must cross the very first admitted
// lend. No stale redraw, extra adoption or second attempt can repair missing text.
fn projected_idle_reveal(app: &mut App, owner: WindowId, pane_id: u64) {
    use crate::app::redraw::redraw_dispatch_tests::counters_of;
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_render_model::{AckReceipt, AckRows, SnapshotSource};
    let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
    assert_eq!(counters_of(app, owner).attempts, 0);
    assert_eq!(app.registry.windows[&owner].panes[&pane_id].observed_output_generation, 0);
    assert!(app.admit_installed_redraw(owner));
    let frame = app.capture_display_frame(owner, outer).unwrap().expect("first revealed frame");
    assert_eq!(frame.entries.len(), 1);
    assert_eq!(frame.entries[0].view.output_generation, 2);
    let mut posts = Vec::new();
    let outcome = app
        .present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                assert!(app.registry.windows[&owner]
                    .tabs
                    .active()
                    .unwrap()
                    .title
                    .contains("latest title"));
                source.lend(|panes| {
                    let pane = &panes[0];
                    assert_eq!(pane.id, pane_id);
                    assert!(pane.is_active);
                    let line = pane.grid.row_at_abs(0).unwrap();
                    assert!(line.iter().take(6).map(|cell| cell.ch).eq("latest".chars()));
                    FrameOutcome {
                        outcome: PresentOutcome::Presented,
                        receipts: vec![AckReceipt::from_read(0, pane.id, pane.grid, AckRows::All)],
                    }
                })
            },
            |id, ticket| {
                posts.push((id, ticket));
                true
            },
        )
        .unwrap();
    assert!(matches!(outcome, Some(PresentOutcome::Presented)));
    let counters = counters_of(app, owner);
    assert_eq!((counters.attempts, counters.snapshot_collections, counters.presented), (1, 1, 1));
    assert_eq!(app.registry.windows[&owner].panes[&pane_id].observed_output_generation, 2);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].0, pane_id);
    app.__test_retire_local_clearance(owner, pane_id, posts[0].1).unwrap();
    assert_eq!(app.__test_window_pending_receipts(owner), Some(0));
}

// The owner's scrollbar is already armed when it becomes invisible. Output queues
// one worker event for two batches, not a scheduled redraw. A live sibling keeps
// the timer and wake accounting observable while the subject is dormant.
fn check_projected_idle(case: &str) {
    use crate::app::{
        output_event::OutputEvent,
        redraw::{
            redraw_dispatch_tests::{counters_of, paced_owners, test_base},
            DueCause,
        },
        status_line::TestStripSettings,
        window_state::window_redraw_requests_for as asks,
    };
    use winit::dpi::PhysicalSize;
    let base = test_base();
    let (mut app, main, child) = paced_owners(base);
    let (owner, peer) = if case == "hidden" { (main, child) } else { (child, main) };
    app.__test_set_frontmost_window(Some(peer));
    app.software_render_degrade = true;
    app.config.appearance.scrollbar = sonicterm_cfg::config::ScrollbarMode::Auto;
    let pane_id = app.registry.windows[&owner].tab_states[0].active_pane;
    let peer_id = app.registry.windows[&peer].tab_states[0].active_pane;
    for id in [owner, peer] {
        let window = app.registry.windows.get_mut(&id).unwrap();
        window.reconcile_display_views();
        window.test_strip_settings =
            Some(TestStripSettings { band_view: Some(Default::default()), ..Default::default() });
    }
    arm_snap_scrollbar(&mut app, owner, pane_id, base);
    arm_snap_scrollbar(&mut app, peer, peer_id, base);
    app.redraw_due = app.frame_due_work_at(base);
    for id in [owner, peer] {
        assert_eq!(
            app.redraw_due
                .iter()
                .filter(|work| work.owner == Some(id) && work.cause == DueCause::Scrollbar)
                .count(),
            1
        );
    }
    let resize = |app: &mut App, width, height| {
        app.refresh_monitor_for_event(
            owner,
            &WindowEvent::Resized(PhysicalSize::new(width, height)),
        )
    };
    match case {
        "hidden" => app.hide_main_window(),
        "occluded" => app.handle_window_occlusion(owner, true),
        "minimized" => resize(&mut app, 0, 0),
        "background" => assert!(app.__test_invoke_activate_tab_in_child(owner, 1)),
        _ => unreachable!(),
    }
    let before = asks(&app.registry.windows[&owner]);
    assert_eq!(app.__test_publish_pane_output(owner, pane_id, b"earlier"), [owner]);
    assert!(app
        .__test_publish_pane_output(owner, pane_id, b"\r\x1b[2Klatest\x1b]2;latest title\x07")
        .is_empty());
    app.note_frame_user_wake();
    app.service_output_event(OutputEvent::Pane { window_id: owner, pane_id }, base);
    assert_eq!(app.frame_counters.as_ref().unwrap().wake_user, 1);
    eprintln!(
        "projected_idle case={case} output requests={}",
        asks(&app.registry.windows[&owner]) - before
    );
    projected_idle_interval(&mut app, owner, peer, base);
    let window = &app.registry.windows[&owner];
    assert_eq!(asks(window), before, "{case}: invisible output asked for a frame");
    assert!(window.panes[&pane_id].display_view().is_none());
    assert_eq!(counters_of(&app, owner).snapshot_collections, 0);
    let prior = asks(window);
    match case {
        "hidden" => app.show_main_window(),
        "occluded" => app.handle_window_occlusion(owner, false),
        "minimized" => resize(&mut app, 800, 480),
        "background" => assert!(app.__test_invoke_activate_tab_in_child(owner, 0)),
        _ => unreachable!(),
    }
    assert!(asks(&app.registry.windows[&owner]) > prior, "no reveal request for {case}");
    projected_idle_reveal(&mut app, owner, pane_id);
}

// App hiding and native occlusion have different owners but both suppress idle work.
#[test]
fn projected_idle_hidden_and_occluded_keep_the_latest_publication() {
    check_projected_idle("hidden");
    check_projected_idle("occluded");
}

// A minimized client can report a zero resize without a native occlusion event.
#[test]
fn projected_idle_minimized_keeps_the_latest_publication() {
    check_projected_idle("minimized");
}

// The OS may drop a pending native redraw on cover. No callback arrives to release
// that credit, so reveal itself must ask once and coalesce subsequent requests.
#[test]
fn projected_idle_reveal_replaces_a_dropped_native_request() {
    use crate::app::{
        redraw::{
            redraw_dispatch_tests::{paced_owners, test_base},
            RedrawCause,
        },
        status_line::TestStripSettings,
        window_state::window_redraw_requests_for as asks,
    };
    let (mut app, main, child) = paced_owners(test_base());
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.test_strip_settings =
            Some(TestStripSettings { band_view: Some(Default::default()), ..Default::default() });
        let before = asks(window);
        app.request_owner_redraw(owner, RedrawCause::Expose);
        assert_eq!(asks(&app.registry.windows[&owner]), before + 1);
        assert!(app.registry.windows[&owner].redraw.request_in_flight);
        app.handle_window_occlusion(owner, true);
        app.handle_window_occlusion(owner, false);
        assert_eq!(asks(&app.registry.windows[&owner]), before + 2);
        app.handle_window_occlusion(owner, false);
        app.request_owner_redraw(owner, RedrawCause::Output);
        assert_eq!(asks(&app.registry.windows[&owner]), before + 2);
    }
}

// Resize and native cover can arrive in either order. Neither a single restored
// dimension nor clearing just one source may resume a covered owner's frame work.
#[test]
fn projected_idle_reveal_requires_both_native_visibility_and_nonempty_size() {
    use crate::app::{
        redraw::redraw_dispatch_tests::{paced_owners, test_base},
        status_line::TestStripSettings,
        window_state::window_redraw_requests_for as asks,
    };
    use winit::dpi::PhysicalSize;
    let base = test_base();
    let (mut app, main, child) = paced_owners(base);
    for owner in [main, child] {
        let resize = |app: &mut App, width, height| {
            app.refresh_monitor_for_event(
                owner,
                &WindowEvent::Resized(PhysicalSize::new(width, height)),
            )
        };
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.test_strip_settings =
            Some(TestStripSettings { band_view: Some(Default::default()), ..Default::default() });
        let before = asks(window);
        if owner == main {
            app.handle_window_occlusion(owner, true);
            resize(&mut app, 0, 480);
            resize(&mut app, 800, 480);
        } else {
            resize(&mut app, 800, 0);
            app.handle_window_occlusion(owner, true);
            resize(&mut app, 0, 480);
            app.handle_window_occlusion(owner, false);
            app.handle_window_occlusion(owner, false);
        }
        let window = &app.registry.windows[&owner];
        assert!(!window.frame_deadlines_allowed());
        assert_eq!(asks(window), before);
        app.handle_window_occlusion(owner, false);
        resize(&mut app, 800, 480);
        resize(&mut app, 800, 480);
        let window = &app.registry.windows[&owner];
        assert!(window.frame_deadlines_allowed());
        assert_eq!(asks(window), before + 1);
        assert_eq!(window.redraw.retained_frame_drops, 1);
    }
}

// While the replacement tab awaits its first frame, a hidden scrollbar must not wake it.
#[test]
fn projected_idle_background_tab_keeps_the_latest_publication() {
    check_projected_idle("background");
}

/// Recovery maintenance never requests a frame or suppresses a coincident or delayed owner deadline.
#[test]
fn recovery_wakes_preserve_due_owner_frames_without_an_idle_heartbeat() {
    use crate::app::redraw::{DueCause, DueWork};
    for frame_offset in [Duration::ZERO, Duration::from_millis(10)] {
        let mut app = app_with_main_window();
        let owner = app.registry.main_window_id.unwrap();
        let now = Instant::now();
        let frame_at = now + frame_offset;
        app.redraw_due = vec![
            DueWork { owner: None, cause: DueCause::GpuRecovery, deadline: now },
            DueWork { owner: Some(owner), cause: DueCause::Frame, deadline: frame_at },
        ];
        app.service_redraw_due(now);
        assert_eq!(app.registry.windows[&owner].redraw.request_in_flight, frame_offset.is_zero());
        app.service_redraw_due(frame_at + Duration::from_millis(1));
        assert!(app.registry.windows[&owner].redraw.request_in_flight);
        assert!(app.redraw_due.is_empty());
    }
    let mut app = app_with_main_window();
    let owner = app.registry.main_window_id.unwrap();
    let now = Instant::now();
    app.request_device_state_redraws();
    assert!(!app.registry.windows[&owner].redraw.request_in_flight);
    app.redraw_due.push(DueWork { owner: None, cause: DueCause::GpuRecovery, deadline: now });
    app.service_redraw_due(now);
    assert!(!app.registry.windows[&owner].redraw.request_in_flight);
    assert!(app.redraw_due.is_empty());
}

#[test]
fn contended_redraw_after_idle_arms_a_future_deadline_without_faking_a_frame() {
    // A failed collection after idle needs a future retry, not the expired successful-frame deadline.
    let mut app = app_with_main_window();
    let now = Instant::now();
    let previous = now - Duration::from_secs(1);
    app.main_mut().unwrap().last_render = previous;
    app.main_mut().unwrap().stream_clock = previous;

    app.defer_redraw_on_lock_contention(true);

    assert!(app.wake_deadline(None).unwrap() > now);
    assert_eq!(app.main().unwrap().last_render, previous);
    assert_eq!(app.main().unwrap().stream_clock, previous, "contention moves neither clock");
    assert!(app.pending_redraw);
    assert!(app.__test_input_dirty());
}

#[test]
fn quit_confirmation_deadline_survives_a_pending_main_window_redraw() {
    // A Cmd+Q confirmation armed just under its full window ago: it expires
    // shortly, well before the next frame boundary.
    let now = Instant::now();
    let mut app = app_with_main_window();
    let armed_at = now - (QUIT_CONFIRM_DURATION - Duration::from_millis(10));
    let quit_deadline = match app.quit_hold.on_press(armed_at, false) {
        crate::app::quit_hold::QuitHoldAction::ShowPrompt { deadline } => deadline,
        other => panic!("first press must arm the confirmation, got {other:?}"),
    };

    // A redraw deferred for vsync pacing, rendered `now`.
    arm_pending_redraw_composing(&mut app, now);
    let frame_boundary = now + COMPOSE_PERIOD;

    // The two are unambiguously apart: quit expires ~10ms out, the frame
    // boundary ~83ms out.
    assert!(
        quit_deadline < frame_boundary,
        "test setup: quit deadline must precede the frame boundary"
    );

    // A deadline is a "wake no later than" bound, so the earliest contributor
    // wins. Taking the frame boundary here would let the confirmation window
    // outlive its due instant by up to one frame period.
    assert_eq!(
        app.wake_deadline(None),
        Some(quit_deadline),
        "pending redraw must min-fold with the quit deadline, not replace it"
    );
}

#[cfg(windows)]
#[test]
fn foreground_probe_input_deadline_is_not_postponed_by_output() {
    // Protect a silent gsudo launch from losing its probe behind a continuing output burst.
    let start = Instant::now();
    let mut app = app_with_main_window();

    app.arm_foreground_probe_after_input(start);
    app.arm_foreground_probe_after_output(start + Duration::from_millis(400));

    let wake = app.services.foreground_schedule.activity_wake.expect("input arms a probe wake");
    assert_eq!(wake.due, start + FOREGROUND_PROCESS_TTL);
    assert!(wake.fixed);

    app.arm_foreground_probe_after_input(start + Duration::from_millis(450));
    assert_eq!(
        app.services
            .foreground_schedule
            .activity_wake
            .expect("later input rearms the fixed wake")
            .due,
        start + Duration::from_millis(450) + FOREGROUND_PROCESS_TTL
    );
}

#[cfg(windows)]
#[test]
fn due_foreground_probe_forces_shell_return_refresh() {
    // Protect a silent command return from retaining its per-tab warning after the cache TTL.
    let start = Instant::now();
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("#1 pwsh");
    let main_id = app.registry.main_window_id.expect("synthetic main window");
    let window = app.registry.windows.get_mut(&main_id).expect("synthetic main state");
    window.panes.get_mut(&pane_id).expect("synthetic pane").fg_proc_cache = Some((
        start,
        Some(sonicterm_io::proc_info::ForegroundProcess { name: "gsudo".into(), privileged: true }),
    ));
    assert!(window.tabs.set_foreground_privileged(0, true));
    app.finish_foreground_process_probe(start, true);

    let due = start + FOREGROUND_PROCESS_TTL;
    let changed = app.refresh_foreground_privileges_if_due(due);

    assert_eq!(changed, vec![main_id]);
    assert!(!app.registry.windows[&main_id].tabs.tabs()[0].foreground_privileged);
    assert!(app.services.foreground_schedule.warning_wake.is_none());
}

#[cfg(windows)]
#[test]
fn foreground_probe_only_wake_yields_to_frame_deadlines() {
    // Protect timer-only samples from repainting unless no frame is already due at that instant.
    let now = Instant::now();
    let probe = now + Duration::from_millis(500);
    let memory = now + Duration::from_secs(30);

    assert!(wake_is_foreground_probe_only(None, Some(probe), Some(memory)));
    assert!(wake_is_foreground_probe_only(None, Some(probe), Some(probe)));
    assert!(!wake_is_foreground_probe_only(Some(probe), Some(probe), Some(memory)));
    assert!(!wake_is_foreground_probe_only(
        Some(now + Duration::from_millis(100)),
        Some(probe),
        Some(memory)
    ));
}

/// Degraded main and child scrollbars contribute their earliest one-shot deadline.
#[test]
fn snap_scrollbars_join_the_render_wake_minimum() {
    let now = Instant::now();
    let mut app = app_with_main_window();
    app.software_render_degrade = true;
    app.config.appearance.scrollbar = sonicterm_cfg::config::ScrollbarMode::Auto;
    let main_id = crate::app::synthetic_main_window_id();
    let child_id = app.__test_seed_child_window(&["child"]);
    let child_pane = app.__test_child_active_pane(child_id).expect("child pane");
    arm_snap_scrollbar(&mut app, main_id, 1, now);
    arm_snap_scrollbar(&mut app, child_id, child_pane, now - Duration::from_millis(200));
    let child_deadline = now - Duration::from_millis(200)
        + Duration::from_millis(crate::app::scrollbar_visibility::IDLE_HIDE_MS);

    assert_eq!(app.wake_deadline(None), Some(child_deadline));
    assert_eq!(
        app.wake_deadline(Some(now + Duration::from_millis(10))),
        Some(now + Duration::from_millis(10)),
        "an earlier notification must remain ahead of scrollbar expiration"
    );
}
