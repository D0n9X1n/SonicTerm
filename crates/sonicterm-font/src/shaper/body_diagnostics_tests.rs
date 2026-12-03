use super::*;

// Captured fingerprints include style but not row or pane; after the cap, known repeats still count.
#[test]
fn body_shape_repeats_are_bounded_and_attempt_local() {
    let _outer = BodyShapeAttempt::install(true, 7, 1, true);
    BodyShapeAttempt::observe("shared", false, false);
    BodyShapeAttempt::observe("shared", false, false);
    BodyShapeAttempt::observe("shared", true, false);
    BodyShapeAttempt::observe("shared", false, true);
    {
        let _inner = BodyShapeAttempt::install(true, 9, 2, false);
        BodyShapeAttempt::observe("shared", false, false);
        ACTIVE.with_borrow(|slot| assert_eq!(slot.as_ref().unwrap().repeats, 0));
    }
    for index in 3..KEY_LIMIT {
        BodyShapeAttempt::observe(&format!("unique-{index}"), false, false);
    }
    BodyShapeAttempt::observe("overflow", false, false);
    BodyShapeAttempt::observe("shared", false, false);
    ACTIVE.with_borrow(|slot| {
        let stats = slot.as_ref().unwrap();
        assert_eq!((stats.keys.len(), stats.repeats, stats.untracked), (KEY_LIMIT, 2, 1));
    });
}

// A disabled nested renderer cannot borrow the outer renderer's keys or time its native work.
#[test]
fn disabled_body_shape_attempt_masks_the_active_attempt() {
    let _outer = BodyShapeAttempt::install(true, 7, 1, false);
    {
        let _inner = BodyShapeAttempt::install(false, 7, 1, false);
        BodyShapeAttempt::observe("ignored", false, false);
        assert!(Operation::Native.start_with(|| panic!("disabled clock read")).is_none());
        assert!(ACTIVE.with_borrow(Option::is_none));
    }
    ACTIVE.with_borrow(|slot| assert!(slot.as_ref().unwrap().keys.is_empty()));
}
