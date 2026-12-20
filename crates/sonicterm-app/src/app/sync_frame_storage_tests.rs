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

/// The frozen recheck reads every admitted pane against one dispatch-clock sample.
#[test]
fn projected_sync_rechecks_the_installed_entries_in_both_roles() {
    for source in [include_str!("window_event.rs"), include_str!("child_window_redraw.rs")] {
        assert!(source.contains("self.draw_projected("));
        assert!(!source.contains("held_sync_states("));
    }
    let source = include_str!("visible_frame.rs");
    let bridge = source.split_once("fn present_projected(").unwrap().1;
    let before = bridge.split_once("window.projected_sync_defers(frame, now)").unwrap().0;
    assert_eq!(before.matches("self.dispatch_now()").count(), 1);
    let check = include_str!("sync_frame.rs").split_once("fn projected_sync_defers(").unwrap().1;
    assert!(check.contains("frame.entries.iter().any("));
    assert!(check.contains("entry.view.payload.facts.synchronized_output()"));
}
