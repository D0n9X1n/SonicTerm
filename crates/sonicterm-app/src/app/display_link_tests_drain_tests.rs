//! A display-link stream whose frames wait for a drawable. The paced period is 10 ms, and output comes each
//! millisecond.

use super::*;

/// Drive `ticks` display refreshes. Frame `n` waited `wait_of(n)` for its drawable. Returns the ticks that got
/// a frame.
fn drive(ticks: u64, wait_of: impl Fn(usize) -> Duration) -> Vec<u64> {
    let (mut app, owner, _log, base) = linked_owner(false);
    let mut drawn = Vec::new();
    for elapsed_ms in 1..=ticks * 10 {
        let now = at_ms(base, elapsed_ms);
        let ticked = elapsed_ms % 10 == 5;
        if ticked {
            set_fake_now(now);
            fire(&mut app, owner);
        }
        if admit_output(&mut app, owner, now) {
            assert!(ticked, "a frame at {elapsed_ms} ms, between two ticks");
            let wait = wait_of(drawn.len());
            drawn.push(elapsed_ms / 10);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.redraw.note_drawable_wait(wait, now);
            complete_at(&mut app, owner, now, FrameSettlement::Presented);
        }
        about_to_wait(&mut app, owner, now);
    }
    drawn
}

/// The ticks among the first `ticks` that `drawn` lacks.
fn skipped(ticks: u64, drawn: &[u64]) -> Vec<u64> {
    (0..ticks).filter(|tick| !drawn.contains(tick)).collect()
}

/// A frame that waited half a refresh or longer for its drawable leaves the next refresh to the display.
#[test]
fn a_full_drawable_queue_gets_one_refresh_to_drain() {
    let slow = |frame| if frame == 3 { Duration::from_millis(5) } else { Duration::from_millis(1) };
    assert_eq!(skipped(20, &drive(20, slow)), [4]);
}

/// Shorter waits are part of drawing and cost no refresh.
#[test]
fn a_short_wait_for_a_drawable_skips_nothing() {
    assert!(skipped(20, &drive(20, |_| Duration::from_micros(4_900))).is_empty());
}

/// A display that is always behind loses one refresh a second, not every other one.
#[test]
fn a_stream_that_always_waits_skips_one_refresh_a_second() {
    assert_eq!(skipped(250, &drive(250, |_| Duration::from_millis(9))), [1, 102, 203]);
}

/// The last frame decides: when it no longer waited, the queue has drained and no refresh is left out for it.
#[test]
fn a_queue_that_drained_by_itself_skips_nothing() {
    let (mut app, owner, _log, base) = linked_owner(false);
    let redraw = &mut app.registry.windows.get_mut(&owner).unwrap().redraw;
    redraw.note_drawable_wait(Duration::from_millis(9), base);
    redraw.note_drawable_wait(Duration::ZERO, at_ms(base, 1));
    assert!(!admit_output(&mut app, owner, at_ms(base, 3)));
    about_to_wait(&mut app, owner, at_ms(base, 3));
    set_fake_now(at_ms(base, 5));
    fire(&mut app, owner);
    assert!(admit_at(&mut app, owner, at_ms(base, 5)));
}

/// Output that ends just before the unused tick still reaches the screen: at the next tick, or at the fallback
/// deadline when no other tick comes.
#[test]
fn the_last_output_is_drawn_after_an_unused_tick() {
    for ticks_go_on in [true, false] {
        let (mut app, owner, log, base) = linked_owner(false);
        let redraw = &mut app.registry.windows.get_mut(&owner).unwrap().redraw;
        redraw.note_drawable_wait(Duration::from_millis(9), base);
        assert!(!admit_output(&mut app, owner, at_ms(base, 3)));
        let deadlines = about_to_wait(&mut app, owner, at_ms(base, 3));
        let running = log.borrow().calls.clone();

        set_fake_now(at_ms(base, 5));
        fire(&mut app, owner);
        assert!(!admit_at(&mut app, owner, at_ms(base, 5)), "this tick is left to the display");
        assert_eq!(about_to_wait(&mut app, owner, at_ms(base, 5)), deadlines, "still armed");
        assert_eq!(log.borrow().calls, running, "the link keeps running");

        let drawn_at = if ticks_go_on {
            set_fake_now(at_ms(base, 15));
            fire(&mut app, owner);
            at_ms(base, 15)
        } else {
            deadlines[0]
        };
        assert!(admit_at(&mut app, owner, drawn_at), "ticks go on: {ticks_go_on}");
    }
}
