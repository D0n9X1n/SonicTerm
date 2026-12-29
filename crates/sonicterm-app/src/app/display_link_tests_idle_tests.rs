//! Streaming output after a display refresh that no frame used. The paced period is 10 ms.

use super::*;

/// Nothing waits for a tick and the last refresh went unused, so an echo goes out at once. The output right
/// after it is paced again, and keeps waiting for its tick however long that takes.
#[test]
fn output_after_an_unused_refresh_does_not_wait_for_a_tick() {
    for child_owner in [false, true] {
        let (mut app, owner, log, base) = linked_owner(child_owner);
        assert!(admit_output(&mut app, owner, at_ms(base, 12)), "child: {child_owner}");
        complete_at(&mut app, owner, at_ms(base, 12), FrameSettlement::Presented);
        about_to_wait(&mut app, owner, at_ms(base, 12));
        assert!(log.borrow().calls.is_empty(), "no link runs for it");

        assert!(!admit_output(&mut app, owner, at_ms(base, 13)));
        assert_eq!(about_to_wait(&mut app, owner, at_ms(base, 13)), vec![at_ms(base, 32)]);
        assert!(!admit_output(&mut app, owner, at_ms(base, 23)), "a waiting stream stays on ticks");
        set_fake_now(at_ms(base, 24));
        fire(&mut app, owner);
        assert!(admit_at(&mut app, owner, at_ms(base, 24)));
        assert_eq!(link_counts(&app, owner), (1, 1, 0));
    }
}

/// A steady stream never alternates between ticks and frames of its own: one frame per tick, and only there.
#[test]
fn a_steady_stream_draws_once_per_tick() {
    let (mut app, owner, _log, base) = linked_owner(false);
    let mut drawn_at_ms = Vec::new();
    for elapsed_ms in 1..=200 {
        let now = at_ms(base, elapsed_ms);
        let ticked = elapsed_ms % 10 == 5;
        if ticked {
            set_fake_now(now);
            fire(&mut app, owner);
        }
        let drawn = if elapsed_ms % 3 == 1 {
            admit_output(&mut app, owner, now)
        } else {
            ticked && admit_at(&mut app, owner, now)
        };
        if drawn {
            drawn_at_ms.push(elapsed_ms);
            complete_at(&mut app, owner, now, FrameSettlement::Presented);
        }
        about_to_wait(&mut app, owner, now);
    }
    assert_eq!(drawn_at_ms, (0..20).map(|tick| tick * 10 + 5).collect::<Vec<_>>());
}

/// An attempt that showed nothing still used its refresh, so its retry waits like any other work.
#[test]
fn a_failed_attempt_is_not_retried_without_a_tick() {
    let (mut app, owner, _log, base) = linked_owner(false);
    assert!(admit_output(&mut app, owner, at_ms(base, 12)));
    let outdated = FrameSettlement::SurfaceRetry(SurfaceRetryReason::Outdated);
    complete_at(&mut app, owner, at_ms(base, 12), outdated);
    assert!(!admit_output(&mut app, owner, at_ms(base, 13)));
}
