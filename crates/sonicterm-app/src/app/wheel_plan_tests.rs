//! Pins the shared wheel rules: gestures, each route, READONLY, and report coordinates.

use std::time::{Duration, Instant};

use sonicterm_vt::vt::MouseTracking;
use winit::dpi::PhysicalPosition;
use winit::event::{MouseScrollDelta, TouchPhase};
use winit::keyboard::ModifiersState;

use super::{plan_wheel, WheelMotion, WheelPlan, WheelRoute, WheelTarget, GESTURE_GAP};

/// A pane with no tracking on the primary screen, pointing at row 4, column 9.
fn primary() -> WheelTarget {
    WheelTarget {
        tracking: MouseTracking::Off,
        alt_screen: false,
        format: sonicterm_vt::vt::MouseFormat::X10,
        application_cursor: false,
        modifiers: ModifiersState::empty(),
        readonly: false,
        cell: Some((4, 9)),
        pixel: (0, 0),
    }
}

/// Feed `deltas` to a new gesture over local scrollback, 10 ms apart, and return each event's lines.
fn gesture_lines(deltas: &[MouseScrollDelta]) -> Vec<i32> {
    let start = Instant::now();
    let mut motion = WheelMotion::default();
    let at = |index: usize| start + Duration::from_millis(10) * index as u32;
    let scroll = WheelRoute::LocalScrollback;
    (0..)
        .zip(deltas)
        .map(|(index, delta)| {
            motion.travel(*delta, TouchPhase::Moved, 16.0, (1, scroll), at(index))
        })
        .collect()
}

/// A vertical trackpad motion of `height_px` in winit's sign.
fn pixels(height_px: f64) -> MouseScrollDelta {
    MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, height_px))
}

/// A mouse notch moves three lines every time, whichever way it turns.
#[test]
fn a_wheel_notch_moves_three_lines() {
    let notch = |ticks| MouseScrollDelta::LineDelta(0.0, ticks);
    assert_eq!(gesture_lines(&[notch(1.0), notch(1.0), notch(1.0)]), [-3, -3, -3]);
    assert_eq!(gesture_lines(&[notch(-1.0), notch(1.0), notch(-2.0)]), [3, -3, 6]);
}

/// The same distance moves the same lines however many events it arrives in, for trackpad pixels
/// and for the fractional notches Windows and X11 send, and the first small motion moves at once.
#[test]
fn a_split_motion_moves_as_far_as_a_whole_one() {
    for total_px in [16.0, 40.0, 160.0, 1000.0] {
        let whole: i32 = gesture_lines(&[pixels(total_px)]).iter().sum();
        for parts in [4usize, 32, 500] {
            let split = gesture_lines(&vec![pixels(total_px / parts as f64); parts]);
            assert_eq!(split[0].signum(), -1, "{total_px} px in {parts} events answered late");
            let lines: i32 = split.iter().sum();
            assert!((lines - whole).abs() <= 1, "{total_px} px in {parts}: {lines}, whole {whole}");
        }
    }
    let eighths = gesture_lines(&[MouseScrollDelta::LineDelta(0.0, -0.125); 8]);
    assert_eq!(eighths.iter().sum::<i32>(), 3, "eight eighths are one notch");
}

/// A phase start or end, a pause, a turn, another route and another cell height each start a new
/// gesture, whose first motion moves at once; a sideways motion moves nothing and ends nothing.
#[test]
fn a_new_gesture_answers_its_first_motion() {
    let start = Instant::now();
    let soon = start + Duration::from_millis(10);
    let scroll = WheelRoute::LocalScrollback;
    let after_nudge = |delta, phase, height_px, route, at| {
        let mut motion = WheelMotion::default();
        assert_eq!(motion.travel(pixels(-1.0), TouchPhase::Moved, 16.0, (1, scroll), start), 1);
        motion.travel(delta, phase, height_px, (1, route), at)
    };
    let nudge = pixels(-1.0);
    assert_eq!(after_nudge(nudge, TouchPhase::Moved, 16.0, scroll, soon), 0, "the same gesture");
    assert_eq!(after_nudge(nudge, TouchPhase::Started, 16.0, scroll, soon), 1);
    assert_eq!(after_nudge(nudge, TouchPhase::Moved, 16.0, scroll, start + GESTURE_GAP), 1);
    assert_eq!(after_nudge(pixels(1.0), TouchPhase::Moved, 16.0, scroll, soon), -1);
    assert_eq!(after_nudge(nudge, TouchPhase::Moved, 20.0, scroll, soon), 1);
    assert_eq!(after_nudge(nudge, TouchPhase::Moved, 16.0, WheelRoute::CursorKeys, soon), 1);

    let mut motion = WheelMotion::default();
    let mut step = |delta, phase| motion.travel(delta, phase, 16.0, (1, scroll), start);
    assert_eq!(step(pixels(-15.0), TouchPhase::Moved), 1);
    assert_eq!(step(pixels(0.0), TouchPhase::Moved), 0);
    assert_eq!(step(pixels(-17.0), TouchPhase::Ended), 1, "32 px are two lines");
    assert_eq!(step(pixels(-1.0), TouchPhase::Moved), 1, "the last gesture ended");
}

/// The pointer has one gesture: moving to another pane and back starts a new one each time, so every
/// pane answers its first motion.
#[test]
fn reaching_another_pane_starts_a_new_gesture() {
    let mut motion = WheelMotion::default();
    let mut nudge = |pane_id| {
        let over = (pane_id, WheelRoute::LocalScrollback);
        motion.travel(pixels(-1.0), TouchPhase::Moved, 16.0, over, Instant::now())
    };
    assert_eq!([nudge(1), nudge(2), nudge(1), nudge(1)], [1, 1, 1, 0]);
}

/// A mouse notch right after a trackpad nudge still moves three lines, whether the system reports
/// the trackpad in pixels or in parts of a notch.
#[test]
fn a_notch_is_never_shortened_by_a_trackpad_nudge() {
    let notch = MouseScrollDelta::LineDelta(0.0, -1.0);
    for nudge in [pixels(-1.0), MouseScrollDelta::LineDelta(0.0, -0.125)] {
        assert_eq!(gesture_lines(&[nudge, notch, notch, nudge]), [1, 3, 3, 0], "{nudge:?}");
    }
}

/// A notch moves exactly three lines after any motion, also after one whose sum is not exact in
/// binary and lands just short of a whole line.
#[test]
fn a_notch_after_an_inexact_sum_moves_exactly_three_lines() {
    let wheel_units = |units: f32| MouseScrollDelta::LineDelta(0.0, -units / 120.0);
    let notch = MouseScrollDelta::LineDelta(0.0, -1.0);
    let motions = [
        vec![wheel_units(52.0), wheel_units(108.0)],
        vec![wheel_units(12.0); 10],
        vec![pixels(-2.0); 12],
        vec![pixels(-1.6); 10],
    ];
    for motion in motions {
        for cell_height_px in [12.0, 16.0, 17.5] {
            let mut gesture = WheelMotion::default();
            let mut step = |delta| {
                let over = (1, WheelRoute::LocalScrollback);
                gesture.travel(delta, TouchPhase::Moved, cell_height_px, over, Instant::now())
            };
            motion.iter().for_each(|delta| {
                step(*delta);
            });
            assert_eq!([step(notch), step(notch)], [3, 3], "{motion:?} at {cell_height_px} px");
        }
    }
}

/// A high-resolution wheel mixes parts of a notch with whole notches in one motion. However they
/// alternate, the total stays within one line of the whole distance.
#[test]
fn mixed_wheel_resolutions_move_the_same_distance() {
    let ticks = |count| MouseScrollDelta::LineDelta(0.0, count);
    let patterns: [&[f32]; 5] =
        [&[0.125, 1.0], &[1.0, 0.125], &[0.5, 2.0, 0.25], &[1.125, 1.0], &[0.125, 0.125, 3.0]];
    for pattern in patterns {
        for repeats in 1..=32 {
            let deltas = pattern.repeat(repeats);
            let whole = gesture_lines(&[ticks(deltas.iter().sum())])[0];
            let events: Vec<_> = deltas.iter().copied().map(ticks).collect();
            let split: i32 = gesture_lines(&events).iter().sum();
            assert!((split - whole).abs() <= 1, "{pattern:?} x {repeats}: {split}, whole {whole}");
        }
    }
}

/// A distance no screen has still gives a finite scroll.
#[test]
fn an_absurd_distance_saturates() {
    assert_eq!(gesture_lines(&[pixels(-f64::MAX), pixels(-f64::MAX)]), [0, 0]);
    assert_eq!(gesture_lines(&[pixels(-1e30), pixels(1e30)]), [i32::MAX, -i32::MAX]);
}

/// An untracked primary screen scrolls locally; zero lines does nothing.
#[test]
fn an_untracked_primary_screen_scrolls_locally() {
    assert_eq!(plan_wheel(-3, primary()), WheelPlan::Scroll(-3));
    assert_eq!(plan_wheel(0, primary()), WheelPlan::None);
}

/// An untracked alternate screen gets one arrow per line, in the pane's cursor-key mode.
#[test]
fn an_untracked_alternate_screen_gets_arrows() {
    let alt = WheelTarget { alt_screen: true, ..primary() };
    assert_eq!(plan_wheel(-2, alt), WheelPlan::Input(b"\x1b[A\x1b[A".to_vec()));
    let application = WheelTarget { application_cursor: true, ..alt };
    assert_eq!(plan_wheel(1, application), WheelPlan::Input(b"\x1bOB".to_vec()));
}

/// Tracking sends one report per line at the hovered cell, 1-based, in SGR or X10.
#[test]
fn tracking_reports_carry_the_hovered_cell() {
    let sgr = WheelTarget {
        tracking: MouseTracking::Button,
        format: sonicterm_vt::vt::MouseFormat::Sgr,
        ..primary()
    };
    assert_eq!(plan_wheel(-1, sgr), WheelPlan::Input(b"\x1b[<64;10;5M".to_vec()));
    let x10 = WheelTarget { format: sonicterm_vt::vt::MouseFormat::X10, ..sgr };
    assert_eq!(plan_wheel(2, x10), WheelPlan::Input([0x1b, b'[', b'M', 97, 42, 37].repeat(2)));
    let nowhere = WheelTarget { cell: None, ..sgr };
    assert_eq!(plan_wheel(-1, nowhere), WheelPlan::Input(b"\x1b[<64;1;1M".to_vec()));
}

/// READONLY keeps the wheel local even when the pane asked for reports or shows an alternate
/// screen.
#[test]
fn readonly_keeps_the_wheel_local() {
    let tracked = WheelTarget { tracking: MouseTracking::Button, readonly: true, ..primary() };
    assert_eq!(plan_wheel(-3, tracked), WheelPlan::Scroll(-3));
    let alt = WheelTarget { alt_screen: true, readonly: true, ..primary() };
    assert_eq!(plan_wheel(3, alt), WheelPlan::Scroll(3));
}

/// Every report format carries the held keys as the bits a click carries (Shift 4, Alt or Super 8,
/// Control 16) without moving the coordinates; the wheel still sends presses only.
#[test]
fn tracking_reports_carry_the_held_modifiers() {
    use sonicterm_vt::vt::MouseFormat;
    for (modifiers, bits) in [
        (ModifiersState::empty(), 0),
        (ModifiersState::SHIFT, 4),
        (ModifiersState::ALT, 8),
        (ModifiersState::SUPER, 8),
        (ModifiersState::CONTROL, 16),
        (ModifiersState::SHIFT | ModifiersState::ALT | ModifiersState::CONTROL, 28),
    ] {
        for (lines, button) in [(-1, 64 + bits), (1, 65 + bits)] {
            let legacy = [b"\x1b[M".as_slice(), &[button as u8 + 32, 42, 37]].concat();
            for (format, expected) in [
                (MouseFormat::X10, legacy.clone()),
                (
                    MouseFormat::Utf8,
                    format!("\x1b[M{}*%", char::from_u32(button + 32).unwrap()).into_bytes(),
                ),
                (MouseFormat::Sgr, format!("\x1b[<{button};10;5M").into_bytes()),
                (MouseFormat::Urxvt, format!("\x1b[{};10;5M", button + 32).into_bytes()),
                (MouseFormat::SgrPixels, format!("\x1b[<{button};70;80M").into_bytes()),
            ] {
                let target = WheelTarget {
                    tracking: MouseTracking::Button,
                    format,
                    modifiers,
                    pixel: (70, 80),
                    ..primary()
                };
                assert_eq!(
                    plan_wheel(lines, target),
                    WheelPlan::Input(expected),
                    "{format:?} {modifiers:?} {lines}"
                );
            }
        }
    }
}

/// Held keys change neither the route nor the cursor keys an untracked alternate screen gets.
#[test]
fn modifiers_leave_routes_and_cursor_keys_alone() {
    let held = WheelTarget { modifiers: ModifiersState::all(), ..primary() };
    assert_eq!(plan_wheel(-3, held), WheelPlan::Scroll(-3));
    let alt = WheelTarget { alt_screen: true, ..held };
    assert_eq!(plan_wheel(-1, alt), WheelPlan::Input(b"\x1b[A".to_vec()));
    let readonly = WheelTarget { tracking: MouseTracking::Button, readonly: true, ..held };
    assert_eq!(plan_wheel(2, readonly), WheelPlan::Scroll(2));
}
