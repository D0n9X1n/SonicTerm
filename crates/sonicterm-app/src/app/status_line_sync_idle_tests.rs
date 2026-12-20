//! A sibling may keep the status sampler live without authorizing hidden redraws.

use super::*;
use crate::app::{
    redraw::redraw_dispatch_tests::{at_ms, paced_owners, set_fake_now, test_base},
    window_state::window_redraw_requests_for as asks,
};
use std::sync::atomic::Ordering;

// Keep real dispatch, output sampling, strip formatting and request accounting. Only the
// missing native renderer's last strip pixel hash is supplied by the recording settings.
fn owners(base: Instant) -> (App, [WindowId; 2]) {
    let (mut app, main, child) = paced_owners(base);
    let config = &mut app.config.status_line;
    config.enabled = true;
    config.left = Some(vec![StatusSegmentId::Out]);
    config.center = Some(Vec::new());
    config.right = Some(Vec::new());
    config.update_interval_ms = 2000;
    for window in app.registry.windows.values_mut() {
        window.test_strip_settings =
            Some(TestStripSettings { visible: true, pixel_hash: Some(0), ..Default::default() });
    }
    let ids = [main, child];
    let _ = sync(&mut app, ids, base);
    assert_eq!(app.status_line.next_sample, Some(at_ms(base, 2000)));
    assert_eq!(sync(&mut app, ids, base), ([0, 0], 0, 0, 0));
    (app, ids)
}

// Per-window asks are observed at the boundary before winit, not inferred from an
// elapsed deadline. App counters distinguish a sample from a redraw of changed pixels.
fn sync(app: &mut App, ids: [WindowId; 2], now: Instant) -> ([u64; 2], u64, u64, u64) {
    set_fake_now(now);
    let _dispatch = app.frame_dispatch_scope();
    let before = app.frame_counters.as_ref().unwrap().status_line;
    let prior = ids.map(|id| asks(&app.registry.windows[&id]));
    let wake = app.sync_status_line(app.dispatch_now());
    assert_eq!(wake, app.status_line.armed_wake);
    let after = app.frame_counters.as_ref().unwrap().status_line;
    let requests =
        std::array::from_fn(|index| asks(&app.registry.windows[&ids[index]]) - prior[index]);
    (
        requests,
        after.samples - before.samples,
        after.wakes - before.wakes,
        after.redraws - before.redraws,
    )
}

fn add_output(app: &App, id: WindowId, bytes: u64) {
    let window = &app.registry.windows[&id];
    let pane = &window.panes[&window.tab_states[window.tabs.active_index()].active_pane];
    assert!(pane.output_counting.load(Ordering::Relaxed));
    pane.output_bytes.fetch_add(bytes, Ordering::Relaxed);
}

// A real due sample first changes both strips. A second sample with identical rates
// must not ask either window for a frame, even though the sampler woke again.
#[test]
fn idle_strip_visible_and_unchanged_samples_separate_wakes_from_redraws() {
    let base = test_base();
    let (mut app, ids) = owners(base);
    for (millis, expected) in [(2000, ([1, 1], 1, 1, 2)), (4000, ([0, 0], 1, 1, 0))] {
        for id in ids {
            add_output(&app, id, 8 << 20);
        }
        assert_eq!(sync(&mut app, ids, at_ms(base, millis)), expected);
    }
}

// The covered owner's latest strip and output must be ready for the first visibility
// frame. Only the eligible sibling asks to draw while the two output rates change.
#[test]
fn idle_strip_covered_owner_keeps_fresh_pixels_without_a_sibling_driven_request() {
    for case in ["native-child", "backend-child", "hidden-main"] {
        let base = test_base();
        let (mut app, [main, child]) = owners(base);
        let hidden_main = case == "hidden-main";
        let (covered, visible) = if hidden_main { (main, child) } else { (child, main) };
        let ids = [covered, visible];
        app.__test_set_frontmost_window(Some(visible));
        match case {
            "hidden-main" => app.hide_main_window(),
            "backend-child" => {
                app.registry.windows.get_mut(&child).unwrap().redraw.backend_occluded = true;
            }
            _ => app.handle_window_occlusion(covered, true),
        }
        let before =
            app.registry.windows[&covered].redraw.cause_generation(RedrawCause::StatusLine);
        let initial =
            app.registry.windows[&covered].test_strip_settings.as_ref().unwrap().pixel_hash;
        app.output_redraw_notification(covered, base);
        assert!(app.registry.windows[&covered].redraw.cause_pending(RedrawCause::Output));
        for id in ids {
            add_output(&app, id, 8 << 20);
        }
        let due = at_ms(base, 2000);
        let observed = sync(&mut app, ids, due);
        let window = &app.registry.windows[&covered];
        assert_ne!(window.test_strip_settings.as_ref().unwrap().pixel_hash, initial);
        assert_eq!(app.status_line.built[&covered].inputs.out_rate, Some(4 << 20));
        assert_eq!(window.redraw.cause_generation(RedrawCause::StatusLine), before + 1);
        assert_eq!(app.status_line.armed_wake, Some(at_ms(base, 4000)));
        assert!(app.frame_due_work_at(due).iter().all(|work| work.owner != Some(covered)));
        assert_eq!(observed, ([0, 1], 1, 1, 1), "{case}");
        if hidden_main {
            app.show_main_window();
        } else {
            app.handle_window_occlusion(covered, false);
        }
        let window = &app.registry.windows[&covered];
        assert!(window.redraw.cause_pending(RedrawCause::Visibility));
        assert!(window.redraw.cause_pending(RedrawCause::Output));
        assert!(window.redraw.cause_pending(RedrawCause::StatusLine));
        assert_eq!(sync(&mut app, ids, due), ([0, 0], 0, 0, 0));
        add_output(&app, covered, 16 << 20);
        add_output(&app, visible, 8 << 20);
        assert_eq!(sync(&mut app, ids, at_ms(base, 4000)), ([1, 0], 1, 1, 1));
    }
}

// A timer can service the status sample and maintenance alongside a cursor deadline.
// Only the eligible cursor owner requests a frame, and future work stays armed.
#[test]
fn idle_strip_timer_tie_keeps_only_the_visible_cursor_request() {
    use crate::app::redraw::{DueCause, DueWork};
    use winit::event::StartCause;

    let base = test_base();
    let (mut app, [main, child]) = owners(base);
    app.handle_window_occlusion(child, true);
    let deadline = app.status_line.armed_wake.unwrap();
    let future = at_ms(base, 3000);
    app.redraw_due = vec![
        DueWork { owner: None, cause: DueCause::Memory, deadline },
        DueWork { owner: None, cause: DueCause::StatusLine, deadline },
        DueWork { owner: Some(main), cause: DueCause::Cursor, deadline },
        DueWork { owner: Some(child), cause: DueCause::Cursor, deadline },
        DueWork { owner: None, cause: DueCause::GpuRecovery, deadline: future },
    ];
    let prior = [main, child].map(|id| asks(&app.registry.windows[&id]));
    let wake = StartCause::ResumeTimeReached { start: base, requested_resume: deadline };
    set_fake_now(deadline);
    app.note_frame_wake(&wake);
    app.service_resume_time(&wake);
    assert_eq!(app.frame_counters.as_ref().unwrap().wake_resume_time, 1);
    assert_eq!(app.redraw_due.len(), 1);
    assert_eq!(app.redraw_due[0].deadline, future);
    assert_eq!(app.redraw_due[0].cause, DueCause::GpuRecovery);
    assert_eq!(asks(&app.registry.windows[&main]), prior[0] + 1);
    assert_eq!(asks(&app.registry.windows[&child]), prior[1]);
    assert_eq!(sync(&mut app, [main, child], deadline), ([0, 0], 1, 1, 0));
}

// A config change must still apply to a covered window. Suppression must not spend the
// dispatch's request slot: a later input after reveal may need it in this same turn.
#[test]
fn idle_strip_covered_scale_change_keeps_settings_and_reveal_request_credit() {
    let base = test_base();
    let (mut app, [main, child]) = owners(base);
    app.handle_window_occlusion(child, true);
    app.config.status_line.font_scale = 0.6;
    let observed = sync(&mut app, [main, child], base);
    for id in [main, child] {
        let settings = app.registry.windows[&id].test_strip_settings.as_ref().unwrap();
        assert!((settings.font_scale - 0.6).abs() < f32::EPSILON);
    }
    assert_eq!(observed, ([1, 0], 0, 0, 0));
    app.handle_window_occlusion(child, false);
    let prior = asks(&app.registry.windows[&child]);
    app.request_redraw_once(child);
    assert_eq!(asks(&app.registry.windows[&child]), prior + 1);
}

// With no eligible owner, sampling pauses unless an assistive client is listening.
// A reader's due sample still updates inputs, not the covered native windows.
#[test]
fn idle_strip_all_covered_keeps_accessibility_sampling_draw_free() {
    let base = test_base();
    let (mut app, ids) = owners(base);
    for id in ids {
        app.handle_window_occlusion(id, true);
    }
    assert_eq!(sync(&mut app, ids, base), ([0, 0], 0, 0, 0));
    assert_eq!(app.status_line.armed_wake, None);
    let mut reader = crate::app::accessibility::WindowAccessibility::default();
    reader.active = true;
    app.accessibility.insert(ids[1], reader);
    assert_eq!(sync(&mut app, ids, base), ([0, 0], 1, 0, 0));
    add_output(&app, ids[1], 8 << 20);
    assert_eq!(sync(&mut app, ids, at_ms(base, 2000)), ([0, 0], 1, 1, 0));
    assert_eq!(app.accessible_inputs(ids[1]).unwrap().out_rate, Some(4 << 20));
}

// Run the same title, strip and band order as about_to_wait. Count both owners across
// the entire dispatch so the second pass cannot hide an extra ask behind the first.
fn band_turn(app: &mut App, ids: [WindowId; 2], now: Instant) -> [u64; 2] {
    set_fake_now(now);
    let _dispatch = app.frame_dispatch_scope();
    let prior = ids.map(|id| asks(&app.registry.windows[&id]));
    assert!(app.native_title_wake(app.dispatch_now()).is_none());
    let _ = app.sync_status_line(app.dispatch_now());
    app.sync_title_bands();
    std::array::from_fn(|index| asks(&app.registry.windows[&ids[index]]) - prior[index])
}

fn band(app: &App, id: WindowId) -> &StatusLineView {
    app.registry.windows[&id].test_strip_settings.as_ref().unwrap().band_view.as_ref().unwrap()
}

// Moving the strip below the title or turning it off exposes the separate name band.
// It must retain the latest background title without asking for a frame until reveal.
#[test]
fn idle_strip_integrated_band_retains_background_title_until_visibility_frame() {
    use crate::app::redraw::FrameSettlement;
    use sonicterm_cfg::status_line::StatusPosition::{Bottom, Top};

    for hidden_main in [false, true] {
        let base = test_base();
        let (mut app, [main, child]) = owners(base);
        let [covered, visible] = if hidden_main { [main, child] } else { [child, main] };
        let ids = [covered, visible];
        app.__test_set_frontmost_window(Some(visible));
        for id in ids {
            let window = app.registry.windows.get_mut(&id).unwrap();
            window.test_strip_settings.as_mut().unwrap().band_view = Some(Default::default());
            window.native_title = Default::default();
        }
        let _ = band_turn(&mut app, ids, base);
        assert_eq!(app.status_line.resolved.position, Top);
        assert!(band(&app, covered).segments.is_empty());
        if hidden_main {
            app.hide_main_window();
        } else {
            app.handle_window_occlusion(covered, true);
        }
        let before =
            app.registry.windows[&covered].redraw.cause_generation(RedrawCause::StatusLine);
        app.config.status_line.position = Bottom;
        let moved = band_turn(&mut app, ids, at_ms(base, 10));
        assert_eq!(band(&app, covered).segments.len(), 1);
        let sibling = band(&app, visible).clone();
        assert_eq!(sibling.segments.len(), 1);
        assert_eq!(
            app.registry.windows[&covered].redraw.cause_generation(RedrawCause::StatusLine),
            before + 1
        );
        app.config.status_line.position = Top;
        let merged = band_turn(&mut app, ids, at_ms(base, 20));
        assert!(band(&app, covered).segments.is_empty());
        app.config.status_line.enabled = false;
        let disabled = band_turn(&mut app, ids, at_ms(base, 30));
        assert_eq!(band(&app, covered).segments.len(), 1);
        // Once the strip is settled off, only the band pass propagates the new text size.
        app.config.status_line.font_scale = 0.6;
        let scaled = band_turn(&mut app, ids, at_ms(base, 40));
        let settings = app.registry.windows[&covered].test_strip_settings.as_ref().unwrap();
        assert!((settings.font_scale - 0.6).abs() < f32::EPSILON);
        // A program's retitle of the same tab is subject to the normal trailing-edge wake.
        app.registry.windows.get_mut(&covered).unwrap().tabs.set_active_title("background build");
        set_fake_now(at_ms(base, 50));
        let wake = app.native_title_wake(app.dispatch_now()).unwrap();
        assert_eq!(wake.cause, crate::app::redraw::DueCause::NativeTitle);
        assert_eq!(wake.deadline, base + crate::app::native_title::NATIVE_TITLE_MIN_INTERVAL);
        let generations = ids
            .map(|id| app.registry.windows[&id].redraw.cause_generation(RedrawCause::StatusLine));
        let retitled = band_turn(&mut app, ids, wake.deadline);
        for (index, id) in ids.into_iter().enumerate() {
            let current =
                app.registry.windows[&id].redraw.cause_generation(RedrawCause::StatusLine);
            assert_eq!(current, generations[index] + u64::from(id == covered));
        }
        let title = app.applied_native_title(covered).unwrap().to_owned();
        assert!(title.ends_with("background build"));
        assert_eq!(band(&app, covered).segments[0].spoken.value, title);
        assert_eq!(band(&app, visible), &sibling);
        assert!(app.registry.windows[&covered].redraw.cause_pending(RedrawCause::StatusLine));
        assert_eq!(band_turn(&mut app, ids, wake.deadline), [0, 0]);
        let prior = ids.map(|id| asks(&app.registry.windows[&id]));
        let drops = app.registry.windows[&covered].redraw.retained_frame_drops;
        if hidden_main {
            app.show_main_window();
        } else {
            app.handle_window_occlusion(covered, false);
        }
        let window = &app.registry.windows[&covered];
        assert_eq!(window.redraw.retained_frame_drops, drops + 1);
        assert!(window.redraw.cause_pending(RedrawCause::Visibility));
        assert!(window.redraw.request_in_flight);
        assert_eq!(asks(window), prior[0] + 1);
        assert_eq!(asks(&app.registry.windows[&visible]), prior[1]);
        // Drive the real admission and settlement adapters with the headless present verdict.
        assert!(app.admit_window_redraw(covered));
        let snapshot = app.snapshot_window_redraw_at(covered, app.dispatch_now()).unwrap();
        assert_eq!(band(&app, covered).segments[0].spoken.value, title);
        app.complete_window_redraw(covered, &snapshot, FrameSettlement::Presented);
        let redraw = &app.registry.windows[&covered].redraw;
        assert_eq!(redraw.last_present, Some(wake.deadline));
        assert!(!redraw.cause_pending(RedrawCause::Visibility));
        assert!(!redraw.cause_pending(RedrawCause::StatusLine));
        assert_eq!(
            [moved, merged, disabled, scaled, retitled],
            [[0, 1], [0, 1], [0, 1], [0, 1], [0, 0]],
            "hidden_main={hidden_main}"
        );
    }
}
