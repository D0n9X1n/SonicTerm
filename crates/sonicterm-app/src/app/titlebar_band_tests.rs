//! Titlebar double-click counting, on every host.

use super::*;

/// The platform's own click count decides when it has one; otherwise two presses within the
/// system's double-click time and rectangle count, and a slower or farther second press does not.
#[test]
fn a_double_click_needs_two_close_presses_in_time() {
    let start = Instant::now();
    let first = Some((start, (100.0, 10.0)));
    let limits = (Duration::from_millis(500), (4.0, 4.0));
    assert!(is_double_click(Some(2), None, start, (0.0, 0.0), limits));
    assert!(!is_double_click(Some(1), first, start, (100.0, 10.0), limits));
    let soon = start + Duration::from_millis(300);
    assert!(is_double_click(None, first, soon, (102.0, 11.0), limits));
    assert!(!is_double_click(None, first, soon, (110.0, 10.0), limits), "moved too far");
    let wide = (Duration::from_millis(500), (8.0, 2.0));
    assert!(is_double_click(None, first, soon, (107.0, 10.0), wide), "the system width");
    let tall = (Duration::from_millis(500), (2.0, 5.0));
    assert!(!is_double_click(None, first, soon, (104.0, 10.0), tall), "a narrow width refuses");
    assert!(is_double_click(None, first, soon, (101.0, 14.0), tall), "a tall height accepts");
    let late = start + Duration::from_millis(600);
    assert!(!is_double_click(None, first, late, (100.0, 10.0), limits), "too slow");
    let slow = (Duration::from_millis(900), (4.0, 4.0));
    assert!(is_double_click(None, first, late, (100.0, 10.0), slow), "the system time");
    assert!(!is_double_click(None, None, soon, (100.0, 10.0), limits), "no first press");
}

/// Each edge shows the matching two-way resize cursor.
#[test]
fn resize_edges_show_their_cursor() {
    assert_eq!(edge_cursor(ResizeEdge::North), CursorIcon::NsResize);
    assert_eq!(edge_cursor(ResizeEdge::West), CursorIcon::EwResize);
    assert_eq!(edge_cursor(ResizeEdge::NorthEast), CursorIcon::NeswResize);
    assert_eq!(edge_cursor(ResizeEdge::SouthEast), CursorIcon::NwseResize);
}

/// A caption button acts only when released over itself with no overlay opened while it was held;
/// moving off it, releasing over another button, or a palette opening cancels it.
#[test]
fn a_caption_press_acts_only_on_its_own_release() {
    use sonicterm_ui::window_band::CaptionButton::{Close, Maximize};
    assert_eq!(release_action(Some(Close), Some(Close), false), Some(Close));
    assert_eq!(release_action(Some(Close), Some(Maximize), false), None, "another button");
    assert_eq!(release_action(Some(Close), None, false), None, "released off the buttons");
    assert_eq!(release_action(Some(Close), Some(Close), true), None, "a palette opened");
    assert_eq!(
        release_action(None, Some(Close), false),
        None,
        "cancelled by a leave or focus loss"
    );
}

/// An overlay that opens, or a band that moves, cancels a held caption button for good: the press
/// is gone after the overlay closes, so its release acts on nothing. Otherwise the press stands.
#[test]
fn an_overlay_or_a_moved_band_cancels_a_held_caption_button() {
    use sonicterm_ui::window_band::CaptionButton::Close;
    let held = CaptionState { pressed: Some(Close), hovered: Some(Close), ..Default::default() };
    assert_eq!(settle_caption(held, false, false), held, "nothing changed");
    let after_palette = settle_caption(held, true, false);
    assert_eq!((after_palette.pressed, after_palette.hovered), (None, None));
    // The palette closed again: the press does not come back, so the release cannot act.
    let closed = settle_caption(after_palette, false, false);
    assert_eq!(release_action(closed.pressed, Some(Close), false), None);
    assert_eq!(settle_caption(held, false, true).pressed, None, "a moved band");
}

/// Through the production handlers on a real window entry: leaving the window or losing focus
/// cancels a held caption button, and the release of a press the band took is swallowed (it is
/// consumed and the flag clears) without acting, whatever the pointer is over.
#[test]
fn leave_and_focus_loss_cancel_and_the_band_release_is_swallowed() {
    use sonicterm_ui::window_band::CaptionButton::Close;
    use winit::event::WindowEvent;
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let child = app.__test_seed_child_window(&["work"]);
    let hold = |app: &mut App| {
        let window = app.registry.windows.get_mut(&child).unwrap();
        window.caption.pressed = Some(Close);
        window.caption.hovered = Some(Close);
        window.band_press_consumed = true;
    };
    for event in [
        WindowEvent::CursorLeft { device_id: winit::event::DeviceId::dummy() },
        WindowEvent::Focused(false),
    ] {
        hold(&mut app);
        app.track_window_band(child, &event);
        let caption = app.registry.windows[&child].caption;
        assert_eq!((caption.pressed, caption.hovered), (None, None), "{event:?} cancels");
    }
    hold(&mut app);
    let (consumed, close) = app.release_window_band(child, 0.0, 0.0);
    assert!(consumed, "the band owns the release");
    assert!(!close, "the release acts on nothing it was not pressed over");
    assert!(!app.registry.windows[&child].band_press_consumed, "and is taken once");
    assert_eq!(app.release_window_band(child, 0.0, 0.0), (false, false), "a later release is free");
}

/// The band sees left input before anything else: a release the band owns is taken before overlay
/// and pane routing in the shared handler, and a press goes to the band before child and main
/// chrome, so neither a palette nor a pane can take it first.
#[test]
fn the_band_routes_before_overlays_panes_and_chrome() {
    let shared = include_str!("window_event.rs");
    let take = shared.find("self.take_band_release(").expect("band release");
    let route = shared.find("self.route_shared_pointer(").expect("shared pointer routing");
    assert!(take < route, "the band's release is taken first");
    let child = include_str!("child_window.rs");
    let band = child.find("self.route_band_left_input(").expect("child band press");
    let chrome = child.find("self.handle_child_left_press_chrome(").expect("child chrome");
    assert!(band < chrome, "a child press reaches the band before its chrome");
    let main = include_str!("window_pointer.rs");
    let body = &main[main.find("fn handle_main_left_mouse_input").expect("main left input")..];
    let band = body.find("self.route_band_left_input(").expect("main band press");
    let chrome = body.find("self.handle_main_left_press_chrome(").expect("main chrome");
    assert!(band < chrome, "a main press reaches the band before its chrome");
}

/// A palette open in the window holding a caption button cancels the press at its next event,
/// before a queued release, even if the palette closes again before that release; a palette open
/// in another window leaves the press alone.
#[test]
fn only_the_window_s_own_palette_cancels_its_caption_press() {
    use sonicterm_ui::window_band::CaptionButton::Minimize;
    use winit::event::WindowEvent;
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let first = app.__test_seed_child_window(&["a"]);
    let second = app.__test_seed_child_window(&["b"]);
    let hold = |app: &mut App, id| {
        let window = app.registry.windows.get_mut(&id).unwrap();
        window.caption.pressed = Some(Minimize);
        window.band_press_consumed = true;
    };
    hold(&mut app, second);
    app.open_status_segments(Some(first), None);
    assert_eq!(app.palette_window(), Some(first));
    let moved = WindowEvent::Focused(true);
    app.track_window_band(second, &moved);
    assert_eq!(app.registry.windows[&second].caption.pressed, Some(Minimize), "another window's");
    hold(&mut app, first);
    app.track_window_band(first, &moved);
    assert_eq!(app.registry.windows[&first].caption.pressed, None, "its own palette cancels");
    app.interaction.command_palette.close();
    assert_eq!(
        app.release_window_band(first, 0.0, 0.0),
        (true, false),
        "the release acts on nothing"
    );
}

/// `toggle_integrated_titlebar` switches the session's titlebar and every terminal window's mode
/// back and forth on macOS, and leaves a report window on the system titlebar; on a platform whose
/// titlebar cannot switch it changes nothing.
#[test]
fn the_titlebar_toggle_switches_terminal_windows_only() {
    use sonicterm_cfg::config::TitlebarMode::{Integrated, Native};
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let terminal = app.__test_seed_child_window(&["a"]);
    let report = app.__test_seed_child_window(&["b"]);
    for id in [terminal, report] {
        app.registry.windows.get_mut(&id).unwrap().titlebar = app.config.window.titlebar;
    }
    app.registry.windows.get_mut(&report).unwrap().role = crate::app::WindowRole::MemoryReport;
    app.registry.windows.get_mut(&report).unwrap().titlebar = Native;
    // The toggle reads the frontmost terminal window's titlebar.
    app.registry.frontmost_window = Some(terminal);
    let start = app.config.window.titlebar;
    app.toggle_integrated_titlebar();
    if !titlebar::titlebar_switchable() {
        // Windows and Linux keep the titlebar they were created with.
        assert_eq!(app.config.window.titlebar, start);
        assert_eq!(app.registry.windows[&terminal].titlebar, start);
        return;
    }
    let flipped = if start == Integrated { Native } else { Integrated };
    assert_eq!(app.config.window.titlebar, flipped, "the session's titlebar switches");
    assert_eq!(app.registry.windows[&terminal].titlebar, flipped, "and each terminal window's");
    assert_eq!(app.registry.windows[&report].titlebar, Native, "a report window keeps its own");
    app.toggle_integrated_titlebar();
    assert_eq!(app.config.window.titlebar, start, "a second toggle switches back");
    assert_eq!(app.registry.windows[&terminal].titlebar, start);
}

/// The toggle switches to the opposite of the frontmost window's titlebar, not of the config
/// default: after a reload has set the default back to integrated while open windows stay native,
/// one toggle makes them integrated, so it is never a no-op.
#[test]
fn the_titlebar_toggle_follows_the_frontmost_window_not_the_config_default() {
    use sonicterm_cfg::config::TitlebarMode::{Integrated, Native};
    if !titlebar::titlebar_switchable() {
        // Only macOS switches a live titlebar; elsewhere the first test covers the no-op.
        return;
    }
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let window = app.__test_seed_child_window(&["a"]);
    app.registry.windows.get_mut(&window).unwrap().titlebar = Native;
    app.registry.frontmost_window = Some(window);
    app.config.window.titlebar = Integrated;
    app.toggle_integrated_titlebar();
    assert_eq!(app.registry.windows[&window].titlebar, Integrated);
    assert_eq!(app.config.window.titlebar, Integrated);
}

/// With mouse clicks off, a press on the window name in the band is empty titlebar space, so it
/// drags the window; with them on, the same press is the name's segment.
#[test]
fn an_inert_name_in_the_band_is_titlebar_space() {
    use sonicterm_gpu::status_strip::{PresentedStatusSegment, StripHit};
    let band = StripHit {
        top: 0.0,
        height: 32.0,
        segments: vec![PresentedStatusSegment {
            id: StatusSegmentId::Window,
            x: 300.0,
            width: 120.0,
            click: Some(sonicterm_ui::status_line::SegmentClick::Action(
                sonicterm_types::Action::RenameWindow,
            )),
        }],
    };
    let on_name = |clickable| segment_or_empty([None, Some(&band)], 350.0, 10.0, clickable);
    assert!(matches!(on_name(false), BandPress::Empty), "clicks off: the press drags");
    assert!(matches!(on_name(true), BandPress::Segment), "clicks on: the name runs Rename");
    assert!(
        matches!(segment_or_empty([None, Some(&band)], 50.0, 10.0, true), BandPress::Empty),
        "space beside the name is titlebar space either way"
    );
}

// Isolate each request site in a fresh dispatch. Give both owners the same change so
// the visible sibling is a positive control, then inspect the state at the reveal snapshot.
fn check_band_reveal(
    cause: Option<RedrawCause>,
    change: impl Fn(&mut App, [WindowId; 2]),
    check: impl Fn(&WindowState),
) {
    use crate::app::{
        redraw::{
            redraw_dispatch_tests::{at_ms, paced_owners, set_fake_now, test_base},
            FrameSettlement,
        },
        status_line::TestStripSettings,
        window_state::window_redraw_requests_for as asks,
    };

    for hidden_main in [false, true] {
        let base = test_base();
        let (mut app, main, child) = paced_owners(base);
        let ids = if hidden_main { [main, child] } else { [child, main] };
        let [covered, visible] = ids;
        app.__test_set_frontmost_window(Some(visible));
        for id in ids {
            let window = app.registry.windows.get_mut(&id).unwrap();
            window.test_strip_settings = Some(TestStripSettings {
                band_view: Some(Default::default()),
                ..Default::default()
            });
        }
        if hidden_main {
            app.hide_main_window();
        } else {
            app.handle_window_occlusion(covered, true);
        }
        set_fake_now(at_ms(base, 20));
        let before = ids.map(|id| asks(&app.registry.windows[&id]));
        let generations = cause
            .map(|cause| ids.map(|id| app.registry.windows[&id].redraw.cause_generation(cause)));
        {
            let _dispatch = app.frame_dispatch_scope();
            change(&mut app, ids);
        }
        for (index, id) in ids.into_iter().enumerate() {
            let window = &app.registry.windows[&id];
            check(window);
            if let Some(cause) = cause {
                assert_eq!(window.redraw.cause_generation(cause), generations.unwrap()[index] + 1);
                assert!(window.redraw.cause_pending(cause));
            }
        }
        let after = ids.map(|id| asks(&app.registry.windows[&id]));
        let drops = app.registry.windows[&covered].redraw.retained_frame_drops;
        set_fake_now(at_ms(base, 40));
        if hidden_main {
            app.show_main_window();
        } else {
            app.handle_window_occlusion(covered, false);
        }
        let window = &app.registry.windows[&covered];
        assert_eq!(window.redraw.retained_frame_drops, drops + 1);
        assert!(window.redraw.request_in_flight);
        assert!(window.redraw.cause_pending(RedrawCause::Visibility));
        assert_eq!(asks(window), after[0] + 1);
        assert_eq!(asks(&app.registry.windows[&visible]), after[1]);
        assert!(app.admit_window_redraw(covered));
        let snapshot = app.snapshot_window_redraw_at(covered, app.dispatch_now()).unwrap();
        check(&app.registry.windows[&covered]);
        app.complete_window_redraw(covered, &snapshot, FrameSettlement::Presented);
        let redraw = &app.registry.windows[&covered].redraw;
        assert_eq!(redraw.last_present, Some(at_ms(base, 40)));
        assert!(!redraw.cause_pending(RedrawCause::Visibility));
        if let Some(cause) = cause {
            assert!(!redraw.cause_pending(cause));
        }
        assert_eq!(
            [after[0] - before[0], after[1] - before[1]],
            [0, 1],
            "hidden_main={hidden_main}"
        );
    }
}

/// A live mode switch reaches both windows even without a simultaneous native refit.
#[cfg(target_os = "macos")]
#[test]
fn idle_caption_toggle_keeps_the_new_mode_until_reveal() {
    use sonicterm_cfg::config::TitlebarMode::{Integrated, Native};
    check_band_reveal(
        None,
        |app, ids| {
            for id in ids {
                app.registry.windows.get_mut(&id).unwrap().titlebar = Native;
            }
            app.toggle_integrated_titlebar();
        },
        |window| assert_eq!(window.titlebar, Integrated),
    );
}

/// A pass that follows no event reuses the last band read until it is stale, so a system timer
/// that turns the run loop cannot keep asking the native window; any event reads it again.
#[test]
fn a_bare_wake_does_not_read_the_bands_again() {
    let start = std::time::Instant::now();
    let mut check = BandCheck::default();
    assert!(check.begin(start), "the first pass reads the bands");
    assert!(!check.begin(start + BAND_RECHECK / 2));
    check.invalidate();
    assert!(check.begin(start + BAND_RECHECK / 2), "an event makes the next pass read them");
    assert!(!check.begin(start + BAND_RECHECK));
    assert!(check.begin(start + BAND_RECHECK / 2 + BAND_RECHECK), "an old read is not trusted");
}

/// A full-screen transition ends without an event, after its last resize. The bands are read again
/// on their own until a window has settled, and for as long as its titlebar has yet to switch, and
/// then the loop may sleep.
#[test]
fn the_bands_are_read_until_a_window_settles() {
    let start = std::time::Instant::now();
    let mut check = BandCheck::default();
    assert_eq!(check.wake(), None);
    check.invalidate();
    assert!(check.begin(start));
    assert_eq!(check.wake(), None, "a key press needs one read");
    check.settle(start);
    let mut now = start;
    let mut reads = 0;
    assert!(check.begin(now));
    while let Some(wake) = check.wake() {
        now = wake;
        reads += 1;
        assert!(check.begin(now), "each wake reads the bands");
    }
    assert_eq!((now, reads), (start + BAND_SETTLE, 10));
    // A first pass that runs late must not leave the end of the interval unread.
    check.settle(start);
    now = start + Duration::from_millis(5);
    assert!(check.begin(now));
    while let Some(wake) = check.wake() {
        now = wake;
        assert!(check.begin(now));
    }
    assert_eq!(now, start + BAND_SETTLE);
    check.switching = true;
    assert_eq!(check.wake(), Some(now + BAND_RECHECK), "a refused switch is tried again");
}

/// A wait pass records focus loss once. Re-reading the same focus adds no damage.
#[test]
fn idle_caption_refresh_retains_the_dimmed_buttons_until_reveal() {
    check_band_reveal(
        Some(RedrawCause::StatusLine),
        |app, ids| {
            for id in ids {
                let window = app.registry.windows.get_mut(&id).unwrap();
                window.caption.focused = true;
                window.test_strip_settings.as_mut().unwrap().caption = Some(window.caption);
                window.test_renderer_focus_marker = Some(false);
            }
            app.refresh_window_bands();
            app.refresh_window_bands();
        },
        |window| {
            assert!(!window.caption.focused);
            assert_eq!(window.test_strip_settings.as_ref().unwrap().caption, Some(window.caption));
        },
    );
}

/// A new band inset still resizes the active terminal before the next visibility frame.
#[test]
fn idle_caption_refit_retains_grid_geometry_until_reveal() {
    use sonicterm_ui::pane::Rect;
    check_band_reveal(
        Some(RedrawCause::Topology),
        |app, ids| {
            for id in ids {
                let window = app.registry.windows.get_mut(&id).unwrap();
                window.test_pane_viewport = Some((Rect::new(0.0, 32.0, 640.0, 320.0), 10.0, 20.0));
                app.refit_window_panes(id);
            }
        },
        |window| {
            let active = window.tab_states[window.tabs.active_index()].active_pane;
            let parser = window.panes[&active].parser.try_lock().unwrap();
            assert_eq!((parser.grid().cols, parser.grid().rows), (64, 16));
        },
    );
}

/// Band tracking cancels both hover and press on blur without losing release ownership.
#[test]
fn idle_caption_cancel_retains_the_released_buttons_until_reveal() {
    use winit::event::WindowEvent;
    check_band_reveal(
        Some(RedrawCause::StatusLine),
        |app, ids| {
            for id in ids {
                let window = app.registry.windows.get_mut(&id).unwrap();
                window.caption.pressed = Some(CaptionButton::Close);
                window.caption.hovered = Some(CaptionButton::Close);
                window.band_press_consumed = true;
                window.test_strip_settings.as_mut().unwrap().caption = Some(window.caption);
                app.track_window_band(id, &WindowEvent::Focused(false));
                assert_eq!(app.release_window_band(id, 0.0, 0.0), (true, false));
            }
        },
        |window| {
            assert_eq!((window.caption.pressed, window.caption.hovered), (None, None));
            assert_eq!(window.test_strip_settings.as_ref().unwrap().caption, Some(window.caption));
            assert!(!window.band_press_consumed);
        },
    );
}
