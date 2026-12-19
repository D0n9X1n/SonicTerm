//! Allocation and ordering contracts for the synchronized-output recheck under parser guards.

use super::{held_sync_states, SyncState};
use crate::app::visible_frame::ParserGuards;
use crate::lib_tests::CountAllocations;
use parking_lot::Mutex;
use sonicterm_grid::grid::Grid;
use sonicterm_ui::pane::Rect;
use sonicterm_vt::vt::{CaptureStagingPool, Parser};

/// Descending ids expose accidental sorting. Distinct full-width epochs and real DEC transitions
/// distinguish adjacent entries, including the tail beyond the common split sizes.
fn measure_held_states(count: usize) -> u64 {
    let pool = CaptureStagingPool::new();
    let mut expected = Vec::with_capacity(count);
    let mut parsers = Vec::with_capacity(count);
    for index in 0..count {
        let id = (count - index) as u64;
        let mut parser = Parser::new_with_staging_pool(Grid::new(8, 3), None, pool.clone());
        let initial = (1_u64 << 48) + 8 * index as u64;
        parser.__test_set_sync_epoch(initial);
        let resets = index % 3 + 1;
        for _ in 0..resets {
            parser.advance(b"\x1b[?2026h\x1b[?2026l");
        }
        let set = index % 2 == 0;
        if set {
            parser.advance(b"\x1b[?2026h");
        }
        let resets = resets as u64;
        expected.push((id, SyncState { set, epoch: initial + resets + u64::from(set), resets }));
        parsers.push((id, Mutex::new(parser)));
    }
    let rect = Rect::new(0.0, 0.0, 80.0, 60.0);
    let guards: ParserGuards<'_> =
        parsers.iter().map(|(id, parser)| (*id, parser.lock(), rect)).collect();
    // The independent owned copy proves that this thread counts cold vector allocation.
    let control = CountAllocations::start();
    let copy = std::hint::black_box(expected.clone());
    let cold = control.count();
    drop(control);
    assert!(cold > 0);
    assert_eq!(copy, expected);

    let counter = CountAllocations::start();
    let states = held_sync_states(&guards);
    let calls = counter.count();
    drop(counter);
    let actual: &[(u64, SyncState)] = &states;
    assert_eq!(actual, expected.as_slice(), "{count} panes");
    calls
}

/// The recheck must not allocate for any ordinary split, even on its first collection.
#[test]
fn held_sync_storage_avoids_allocations_through_32_panes() {
    let calls = [1, 2, 4, 8, 16, 32].map(measure_held_states);
    assert_eq!(calls, [0; 6], "allocation calls at 1, 2, 4, 8, 16 and 32 panes");
}

/// A large split may use heap storage but must not truncate or reorder the guarded states.
#[test]
fn held_sync_storage_preserves_all_65_panes() {
    measure_held_states(65);
}

/// Both adapters must read the collected guards once, then sample the clock immediately before
/// the hold decision. Strip comments and literals so an example cannot satisfy the wiring check.
#[test]
fn held_sync_storage_precedes_the_dispatch_clock_in_both_roles() {
    for (role, source) in [
        ("main", include_str!("window_event.rs")),
        ("child", include_str!("child_window_redraw.rs")),
    ] {
        let (_, code) = crate::app::source_scan_support::code_views(source);
        let compact: String = code.split_whitespace().collect();
        let order = concat!(
            "letframe_snapshot=frame.snapshot.take();",
            "letsync_states=super::sync_frame::held_sync_states(&frame.guards);",
            "letnow=self.dispatch_now();",
            "ifself.abandon_synchronized_frame(win_id,&sync_states,now){",
        );
        assert_eq!(compact.matches("held_sync_states(").count(), 1, "{role}");
        assert!(compact.contains(order), "{role}: recheck must use the guarded states");
    }
}
