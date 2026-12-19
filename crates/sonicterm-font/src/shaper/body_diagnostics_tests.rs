use super::*;
use crate::locator::{FontDataHandle, FontDataSource, FontOrigin};

/// Only a matching source, collection index, variation and load context identifies a reopen.
/// An intervening candidate and a nested generation cannot disturb the outer attempt.
#[test]
fn body_shape_cold_candidates_are_local_and_bounded() {
    let mut face = FontDataHandle {
        source: FontDataSource::OnDisk("one/font.ttf".into()),
        index: 0,
        variation: 0,
        origin: FontOrigin::Gdi,
        coverage: None,
    };
    let _outer = BodyShapeAttempt::install(true, 3, 7, true);
    let open = |face: &FontDataHandle, context, dpi| {
        let mut timer = OperationTimer::cold(face, context, dpi).unwrap();
        timer.opened();
    };
    open(&face, 1, 96);
    let other =
        FontDataHandle { source: FontDataSource::OnDisk("two/font.ttf".into()), ..face.clone() };
    open(&other, 1, 96);
    open(&face, 1, 96);
    open(&face, 2, 96);
    open(&face, 1, 144);
    face.variation = 1;
    open(&face, 1, 96);
    face.variation = 0;
    assert_eq!(candidate_counts(), (5, 1, 0, 0, 0));
    {
        let _inner = BodyShapeAttempt::install(true, 3, 8, false);
        open(&face, 1, 96);
        assert_eq!(candidate_counts(), (1, 0, 0, 0, 0));
    }
    for index in 1..=KEY_LIMIT as u32 {
        face.index = index;
        open(&face, 1, 96);
    }
    open(&other, 1, 96);
    let (first, repeats, untracked, failures, unloads) = candidate_counts();
    assert_eq!((first, repeats, untracked, failures, unloads), (KEY_LIMIT as u64, 2, 5, 0, 0));
    assert_eq!(operation_counts().1, first + repeats + untracked);
    let _disabled = BodyShapeAttempt::install(false, 0, 0, false);
    assert!(OperationTimer::cold(&face, 1, 96).is_none());
    note_discovered_unload();
    assert!(ACTIVE.with_borrow(Option::is_none));
}

/// Memory sources can share a name without sharing a backing store. Clones share the store.
#[test]
fn body_shape_candidates_distinguish_same_named_memory_buffers() {
    let make = || FontDataHandle {
        source: FontDataSource::Memory {
            name: "same".into(),
            data: std::sync::Arc::new(vec![7u8].into_boxed_slice()),
        },
        index: 0,
        variation: 0,
        origin: FontOrigin::Gdi,
        coverage: None,
    };
    let _attempt = BodyShapeAttempt::install(true, 0, 0, false);
    let first = make();
    let second = make();
    for handle in [first.clone(), second, first] {
        drop(OperationTimer::cold(&handle, 1, 96));
    }
    assert_eq!(candidate_counts(), (2, 1, 0, 3, 0));
}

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

/// The public diagnostic must keep cache lookups and only the body's own native operations
/// alongside the whole-attempt totals, rather than folding chrome into a candidate hit rate.
#[test]
fn body_shape_reuse_has_separate_attempt_denominators() {
    let source = include_str!("body_diagnostics.rs");
    let summary = source.split_once("impl Drop for BodyShapeAttempt").unwrap().1;
    for field in ["body_row_hits", "body_row_misses", "body_native_calls", "body_native_ns"] {
        assert!(summary.contains(&format!("{field} =")), "missing {field}");
    }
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
