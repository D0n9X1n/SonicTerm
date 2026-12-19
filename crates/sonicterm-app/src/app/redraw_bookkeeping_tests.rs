//! Scheduler-only allocation and ownership contracts; guarded frame assembly is outside the probes.

use super::redraw_tests::{method_body, owners};
use super::*;
use crate::app::spawn_pane::{pack_sync_deadline, sync_word_of};
use crate::app::visible_frame::{FrameUnavailable, LayoutInvalid};
use crate::app::{next_pane_id, Grid, Mutex, PaneState, PaneTree, Parser, Tab, TabState};
use crate::lib_tests::CountAllocations;
use sonicterm_cfg::keymap::Direction;
use sonicterm_vt::vt::SyncState;
use std::sync::Arc;

fn pane() -> PaneState {
    PaneState::new(Arc::new(Mutex::new(Parser::new(Grid::new(2, 1)))), None)
}

// Split breadth first so the retention boundary doesn't require a deep call stack.
fn grow(window: &mut WindowState, count: usize) {
    let mut ids = window.tab_states[0].tree.leaves();
    while ids.len() < count {
        let id = next_pane_id();
        let parent = ids[ids.len() / 2];
        assert!(window.tab_states[0].tree.split(parent, Direction::Right, id));
        window.panes.insert_for_test(id, pane());
        ids.push(id);
    }
}

fn fixture(child_role: bool, visible: usize) -> (App, WindowId) {
    let (mut app, main, child) = owners();
    let owner = if child_role { child } else { main };
    let window = app.registry.windows.get_mut(&owner).unwrap();
    grow(window, visible);
    while window.tab_states.len() < 101 {
        let id = next_pane_id();
        window.panes.insert_for_test(id, pane());
        window.tabs.insert_inactive(window.tab_states.len(), Tab::new("hidden"));
        window.tab_states.push(TabState::new(PaneTree::leaf(id), id));
    }
    window.redraw.last_present = Some(Instant::now());
    (app, owner)
}

fn counted<Value>(action: impl FnOnce() -> Value) -> (Value, u64) {
    let counter = CountAllocations::start();
    let value = std::hint::black_box(action());
    (value, counter.count())
}

// A future badge can span many unrelated event turns. Neither owner should need a new
// allocation to keep it armed or wake before its own transition.
#[test]
fn warm_future_badges_reuse_the_wait_list_in_both_roles() {
    let (mut app, main, child) = owners();
    let now = Instant::now();
    let first = now + Duration::from_secs(2);
    let second = first + Duration::from_secs(1);
    for (owner, until) in [(main, first), (child, second)] {
        app.registry
            .windows
            .get_mut(&owner)
            .unwrap()
            .tabs
            .set_command_status(0, CommandStatus::Done { exit: Some(0), until });
    }
    let (reference, control) = counted(|| app.frame_due_work_at(now));
    assert!(control > 0, "the fresh deadline list must reach the allocator");
    for (owner, until) in [(main, first), (child, second)] {
        assert!(reference.iter().any(|work| work.owner == Some(owner) && work.deadline == until));
    }
    app.redraw_due = reference.clone();
    for _ in 0..3 {
        let backing = app.redraw_due.as_ptr();
        let ((), service) = counted(|| app.service_redraw_due(now));
        let (next, rebuild) = counted(|| app.refresh_frame_due_work_at(now));
        assert_eq!((service, rebuild), (0, 0));
        assert_eq!(next.as_ptr(), backing);
        assert_eq!(next.len(), reference.len());
        for (actual, expected) in next.iter().zip(&reference) {
            assert_eq!(actual.owner, expected.owner);
            assert_eq!(actual.deadline, expected.deadline);
            assert_eq!(actual.cause, expected.cause);
        }
        app.redraw_due = next;
    }
    app.service_redraw_due(first);
    assert!(app.registry.windows[&main].redraw.request_in_flight);
    assert!(!app.registry.windows[&child].redraw.request_in_flight);
    assert!(app.redraw_due.iter().any(|work| work.owner == Some(child) && work.deadline == second));
}

// An elapsed maintenance token must not rebuild, sort or deduplicate the armed list. Only a
// complete fold can discard an oversized allocation and replace stale tokens with live deadlines.
#[test]
fn maintenance_due_preserves_interleaved_future_work_in_place() {
    let identity = |work: &DueWork| (work.owner, work.cause, work.deadline);
    // Four survivors per batch put the larger case just beyond the 256-entry retention limit.
    let measurements = [1, 65].map(|batches| {
        let (mut app, main, child) = owners();
        let now = Instant::now();
        let first = now + Duration::from_secs(2);
        let second = first + Duration::from_secs(1);
        let [earlier, later] = [(main, first), (child, second)].map(|(owner, until)| {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.tabs.set_command_status(0, CommandStatus::Done { exit: Some(0), until });
            window.command_badge_due(owner, now).next().expect("live badge")
        });
        let due = DueWork { owner: None, cause: DueCause::Memory, deadline: now };
        // The same maintenance identity also occurs in the future. Distinct deadlines across
        // batches make lost tail entries and reordering visible even among duplicate badges.
        for batch in 0..batches {
            let future = DueWork { deadline: second + Duration::from_secs(batch + 1), ..due };
            app.redraw_due.extend([later, due, earlier, future, later]);
        }
        let expected: Vec<_> =
            app.redraw_due.iter().filter(|work| work.deadline > now).map(identity).collect();
        let backing = (app.redraw_due.as_ptr(), app.redraw_due.capacity());
        let ((), allocations) = counted(|| app.service_redraw_due(now));
        let reused = (app.redraw_due.as_ptr(), app.redraw_due.capacity()) == backing;
        assert!(app.redraw_due.iter().map(identity).eq(expected));
        for owner in [main, child] {
            let redraw = &app.registry.windows[&owner].redraw;
            assert!(!redraw.request_in_flight && !redraw.has_pending());
        }
        if batches > 1 {
            assert!(app.redraw_due.len() > 256);
            let live = app.frame_due_work_at(now);
            app.redraw_due = app.refresh_frame_due_work_at(now);
            assert!(app.redraw_due.capacity() <= 256);
            assert!(app.redraw_due.iter().map(identity).eq(live.iter().map(identity)));
        }
        app.service_redraw_due(first);
        let main_window = &app.registry.windows[&main];
        assert_eq!(main_window.tabs.tabs()[0].command, CommandStatus::Idle);
        assert!(main_window.redraw.request_in_flight);
        assert_eq!(main_window.redraw.cause_generation(RedrawCause::Chrome), 1);
        let waiting = &app.registry.windows[&child].redraw;
        assert!(!waiting.request_in_flight && !waiting.has_pending());
        app.service_redraw_due(second);
        let child_window = &app.registry.windows[&child];
        assert_eq!(child_window.tabs.tabs()[0].command, CommandStatus::Idle);
        assert!(child_window.redraw.request_in_flight);
        assert_eq!(child_window.redraw.cause_generation(RedrawCause::Chrome), 1);
        assert_eq!(app.registry.windows[&main].redraw.cause_generation(RedrawCause::Chrome), 1);
        (allocations, reused)
    });
    assert_eq!(
        measurements,
        [(0, true); 2],
        "(allocations, same storage) for small and oversized lists"
    );
}

// A large burst must preserve every future token until the next complete fold. Rebuilding
// from the live owners releases excess storage and must not carry stale deadlines forward.
#[test]
fn oversized_future_list_is_preserved_until_recomputed() {
    let (mut app, _, _) = owners();
    let now = Instant::now();
    let maintenance =
        DueWork { owner: None, cause: DueCause::Memory, deadline: now + Duration::from_secs(1) };
    app.redraw_due = vec![maintenance; 513];
    let ((), service) = counted(|| app.service_redraw_due(now));
    assert_eq!(app.redraw_due.len(), 513);
    assert_eq!(service, 0);
    let rebuilt = app.refresh_frame_due_work_at(now);
    assert!(rebuilt.capacity() <= 256);
    assert!(!rebuilt.iter().any(|work| work.cause == DueCause::Memory));
}

// Measure each operation separately. The oracle, guarded input slice and logging allocate outside it.
#[test]
fn warm_bookkeeping_allocates_nothing_in_either_role() {
    let now = Instant::now();
    let mut measurements = Vec::new();
    for child in [false, true] {
        for visible in [1, 4, 32] {
            let (mut app, owner) = fixture(child, visible);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let ids = window.tab_states[0].tree.leaves();
            let states: Vec<_> = ids.iter().map(|&id| (id, SyncState::default())).collect();
            drop(window.capture_redraw_snapshot());
            assert!(!window.visible_output_advanced());
            assert_eq!(window.sync_wake_at(now), now);
            window.record_attempt_sync_resets();
            assert!(!app.abandon_synchronized_frame(owner, &states, now));
            app.registry.windows.get_mut(&owner).unwrap().credit_sync_resets(true);
            for round in 1..=2 {
                let window = app.registry.windows.get_mut(&owner).unwrap();
                for (&id, pane) in window.panes.iter() {
                    pane.output_generation.store(id + round, Ordering::Release);
                    pane.sync_resets.store(id, Ordering::Relaxed);
                }
                let (snapshot, capture) = counted(|| window.capture_redraw_snapshot());
                assert_eq!(snapshot.panes.as_ref().unwrap().len(), visible + 100);
                for (entry, &id) in snapshot.panes.as_ref().unwrap().iter().zip(window.panes.keys())
                {
                    assert_eq!((entry.id, entry.generation), (id, id + round));
                }
                window.settle_output_snapshot(&snapshot);
                assert!(window
                    .panes
                    .iter()
                    .all(|(&id, pane)| pane.observed_output_generation == id + round));
                drop(snapshot);
                let (advanced, visibility) = counted(|| window.visible_output_advanced());
                assert!(!advanced);
                let (wake, hold) = counted(|| window.sync_wake_at(now));
                assert_eq!(wake, now);
                let ((), record) = counted(|| window.record_attempt_sync_resets());
                assert!(window
                    .redraw
                    .attempt_sync_resets
                    .iter()
                    .copied()
                    .eq(ids.iter().map(|&id| (id, id))));
                let (held, guarded) =
                    counted(|| app.abandon_synchronized_frame(owner, &states, now));
                assert!(!held);
                let window = app.registry.windows.get_mut(&owner).unwrap();
                let ((), success) = counted(|| window.credit_sync_resets(true));
                window.record_attempt_sync_resets();
                let ((), failed) = counted(|| window.credit_sync_resets(false));
                let counts = [capture, visibility, hold, record, guarded, success, failed];
                eprintln!(
                    "owner={owner:?} child={child} visible={visible} hidden=100 round={round} \
                     first={} last={} allocations(capture,visibility,hold,record,guarded,success,failed)={counts:?}",
                    ids[0], ids[visible - 1]
                );
                measurements.push(counts);
            }
        }
    }
    assert_eq!(measurements, [[0; 7]; 12]);
}

// Retaining a clone keeps its old contents valid while a new attempt records all panes in map order.
#[test]
fn snapshots_preserve_identity_across_overlap_transfer_and_replacement() {
    let (mut app, main, child) = owners();
    let window = app.registry.windows.get_mut(&child).unwrap();
    grow(window, 32);
    let hidden = window.tab_states[1].active_pane;
    let active = window.tab_states[0].active_pane;
    window.panes[&hidden].output_generation.store(3, Ordering::Release);
    assert!(!window.visible_output_advanced());
    let first = window.capture_redraw_snapshot();
    let (copy, cloning) = counted(|| first.clone());
    window.panes[&active].output_generation.store(4, Ordering::Release);
    let second = window.capture_redraw_snapshot();
    assert_ne!(first.panes.as_ref().unwrap().as_ptr(), second.panes.as_ref().unwrap().as_ptr());
    drop(first);
    window.panes[&active].output_generation.store(5, Ordering::Release);
    window.settle_output_snapshot(&copy);
    assert_eq!(window.panes[&active].observed_output_generation, 0);
    assert_eq!(window.panes[&hidden].observed_output_generation, 3);
    window.settle_output_snapshot(&second);
    assert_eq!(window.panes[&active].observed_output_generation, 4);
    assert!(window.visible_output_advanced());
    let moved = window.panes.remove_for_test(&active).unwrap();
    let replacement = next_pane_id();
    window.panes.insert_for_test(replacement, pane());
    window.settle_output_snapshot(&second);
    assert_eq!(window.panes[&replacement].observed_output_generation, 0);
    let third = window.capture_redraw_snapshot();
    let captured = third.panes.as_ref().unwrap();
    assert!(!captured.iter().any(|entry| entry.id == active));
    assert!(captured.iter().any(|entry| entry.id == replacement));
    let destination = app.registry.windows.get_mut(&main).unwrap();
    destination.panes.insert_for_test(active, moved);
    let transferred = destination.capture_redraw_snapshot();
    assert!(transferred
        .panes
        .as_ref()
        .unwrap()
        .iter()
        .any(|entry| entry.id == active && entry.generation == 5));
    assert!(copy
        .panes
        .as_ref()
        .unwrap()
        .iter()
        .any(|entry| entry.id == active && entry.generation == 0));
    assert_eq!(cloning, 0, "snapshot clones share the frozen buffer");
}

// Pin the absence of sorting independently of the randomized pane-map iteration order.
#[test]
fn generation_capture_does_not_sort_the_owner_map() {
    let source = include_str!("redraw.rs").replace("\r\n", "\n");
    let capture = method_body(&source, "fn capture_redraw_snapshot(");
    assert!(!capture.contains(".sort"));
}

// A zoomed tab contributes exactly one pane, and missing leaves contribute no atomic reads or credits.
#[test]
fn shown_panes_match_the_leaf_oracle_and_earliest_hold() {
    let now = crate::app::sync_clock::origin() + Duration::from_secs(5);
    for child in [false, true] {
        let (mut app, owner) = fixture(child, 4);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let ids = window.tab_states[0].tree.leaves();
        let hidden = window.tab_states[1].active_pane;
        window.panes[&hidden].output_generation.store(1, Ordering::Release);
        for (&id, delay) in ids.iter().chain([&hidden]).zip([90, 30, 60, 10, 1]) {
            let pane = &window.panes[&id];
            let deadline = now + Duration::from_millis(delay);
            pane.sync_deadline_word.store(pack_sync_deadline(1, deadline), Ordering::Relaxed);
            pane.sync_word.store(
                sync_word_of(SyncState { set: true, epoch: 1, resets: 0 }),
                Ordering::Release,
            );
            pane.sync_resets.store(id, Ordering::Relaxed);
        }
        window.panes.remove_for_test(&ids[3]).unwrap();
        assert_eq!(window.sync_wake_at(now), now + Duration::from_millis(30));
        assert!(!window.visible_output_advanced());
        window.panes[&ids[1]].output_generation.store(2, Ordering::Release);
        assert!(window.visible_output_advanced());
        window.record_attempt_sync_resets();
        assert!(window
            .redraw
            .attempt_sync_resets
            .iter()
            .copied()
            .eq(ids[..3].iter().map(|&id| (id, id))));
        assert!(window.tab_states[0].tree.toggle_zoom(ids[0]));
        let (advanced, visibility) = counted(|| window.visible_output_advanced());
        let (deadline, hold) = counted(|| window.sync_wake_at(now));
        let ((), record) = counted(|| window.record_attempt_sync_resets());
        assert!(!advanced);
        assert_eq!(deadline, now + Duration::from_millis(90));
        assert_eq!(window.redraw.attempt_sync_resets, [(ids[0], ids[0])]);
        window.tab_states.clear();
        window.record_attempt_sync_resets();
        assert!(window.redraw.attempt_sync_resets.is_empty());
        assert!(!window.visible_output_advanced());
        assert_eq!(window.sync_wake_at(now), now);
        assert_eq!([visibility, hold, record], [0; 3]);
    }
}

// Growing just beyond half the bound must not double capacity past the retention limit.
#[test]
fn warm_growth_through_the_cap_keeps_full_reusable_buffers() {
    let (mut app, main, _) = owners();
    let mut costs = Vec::new();
    for size in [130, 131, 256] {
        let window = app.registry.windows.get_mut(&main).unwrap();
        grow(window, size);
        let snapshot = window.capture_redraw_snapshot();
        assert_eq!(snapshot.panes.as_ref().unwrap().len(), size);
        assert!(snapshot.panes.as_ref().unwrap().capacity() <= 256);
        drop(snapshot);
        window.record_attempt_sync_resets();
        assert_eq!(window.redraw.attempt_sync_resets.len(), size);
        assert!(window.redraw.attempt_sync_resets.capacity() <= 256);
        window.credit_sync_resets(false);
        let ((), allocations) = counted(|| {
            drop(window.capture_redraw_snapshot());
            window.record_attempt_sync_resets();
            window.credit_sync_resets(true);
        });
        eprintln!("owner={main:?} panes={size} warm_allocations={allocations}");
        costs.push(allocations);
    }
    assert_eq!(costs, [0; 3]);
}

// Oversized attempts still capture and credit the last leaf, but must not pin their backing storage.
#[test]
fn oversized_attempts_are_complete_but_not_retained() {
    let (mut app, main, _) = owners();
    let window = app.registry.windows.get_mut(&main).unwrap();
    grow(window, 257);
    for (&id, pane) in window.panes.iter() {
        pane.output_generation.store(id, Ordering::Release);
        pane.sync_resets.store(id, Ordering::Relaxed);
    }
    let snapshot = window.capture_redraw_snapshot();
    assert_eq!(snapshot.panes.as_ref().unwrap().len(), 257);
    assert!(window.redraw.generation_buffer.is_none());
    window.settle_output_snapshot(&snapshot);
    assert!(window.panes.iter().all(|(&id, pane)| pane.observed_output_generation == id));
    drop(snapshot);
    window.record_attempt_sync_resets();
    assert_eq!(window.redraw.attempt_sync_resets.len(), 257);
    window.credit_sync_resets(true);
    assert!(window.panes.iter().all(|(&id, pane)| pane.presented_sync_resets == id));
    assert_eq!(window.redraw.attempt_sync_resets.capacity(), 0);
    let states: Vec<_> = window.panes.keys().map(|&id| (id, SyncState::default())).collect();
    assert!(!app.abandon_synchronized_frame(main, &states, Instant::now()));
    let window = app.registry.windows.get_mut(&main).unwrap();
    assert_eq!(window.redraw.attempt_sync_resets.len(), 257);
    window.credit_sync_resets(false);
    assert_eq!(window.redraw.attempt_sync_resets.capacity(), 0);
    let ((), allocations) = counted(|| drop(window.capture_redraw_snapshot()));
    assert!(allocations > 0, "a temporary snapshot is not retained");
    assert_eq!(counted(|| window.record_attempt_sync_resets()).1, 1, "one full temporary buffer");
}

// The actual guarded set can be smaller and newer than the admission set. Never spend a discarded credit.
#[test]
fn guarded_replacement_supersedes_provisional_credits_without_allocating() {
    let (mut app, owner) = fixture(false, 4);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let id = window.tab_states[0].active_pane;
    for pane in window.panes.values() {
        pane.sync_resets.store(7, Ordering::Relaxed);
    }
    window.record_attempt_sync_resets();
    let guarded = [(id, SyncState { resets: 9, ..Default::default() })];
    let (held, allocations) =
        counted(|| app.abandon_synchronized_frame(owner, &guarded, Instant::now()));
    assert!(!held);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert_eq!(window.redraw.attempt_sync_resets, [(id, 9)]);
    window.credit_sync_resets(true);
    assert!(window
        .panes
        .iter()
        .all(|(&key, pane)| pane.presented_sync_resets == if key == id { 9 } else { 0 }));
    window.record_attempt_sync_resets();
    window.credit_sync_resets(false);
    window.credit_sync_resets(true);
    assert_eq!(window.panes[&id].presented_sync_resets, 9);
    assert_eq!(allocations, 0);
}

// The synchronized hold abandons provisional credits without acknowledging the guarded update.
#[test]
fn held_attempt_discards_credits_in_both_roles() {
    for child in [false, true] {
        let (mut app, owner) = fixture(child, 1);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let id = window.tab_states[0].active_pane;
        window.panes[&id].sync_resets.store(7, Ordering::Relaxed);
        window.record_attempt_sync_resets();
        let held = SyncState { set: true, epoch: 1, resets: 0 };
        assert!(app.abandon_synchronized_frame(owner, &[(id, held)], Instant::now()));
        assert!(app.registry.windows[&owner].redraw.attempt_sync_resets.is_empty());
    }
}

// All collection exits share the same reset cleanup, including when the retained limit is exceeded.
#[test]
fn unavailable_frames_drop_oversized_credit_storage() {
    let mut remaining = Vec::new();
    for why in [
        FrameUnavailable::NoLayout,
        FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingTabState),
        FrameUnavailable::Contended { pane_id: 1, images: false },
    ] {
        let (mut app, main, child) = owners();
        for owner in [main, child] {
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let id = window.tab_states[0].active_pane;
            window.redraw.attempt_sync_resets = vec![(id, 9); 257];
            app.visible_frame_unavailable(owner, why, false, Instant::now());
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let credits = &window.redraw.attempt_sync_resets;
            eprintln!(
                "owner={owner:?} unavailable={why:?} remaining={} capacity={}",
                credits.len(),
                credits.capacity()
            );
            remaining.push((credits.len(), credits.capacity()));
            window.credit_sync_resets(true);
            remaining.push((window.panes[&id].presented_sync_resets as usize, 0));
        }
    }
    assert_eq!(remaining, [(0, 0); 12]);
}

// Native-only renderer exits must abandon the attempt even if the snapshot or active pane disappeared.
#[test]
fn missing_renderer_and_late_noncompletion_discard_credits() {
    // Preflight and late projection rejection discard provisional credits without settlement.
    let source = include_str!("frame_projection.rs");
    let early = source
        .split_once("window.renderer.as_ref() else")
        .unwrap()
        .1
        .split_once("return Ok(None);")
        .unwrap()
        .0;
    assert!(early.contains("discard_sync_resets("));
    assert!(source
        .split_once("let frame = self.capture_display_frame(")
        .unwrap()
        .1
        .contains("window.discard_sync_resets()"));
    let bridge = include_str!("visible_frame.rs");
    for gate in
        ["!frame.can_project(window)", "!frame.apply_draw_overlay(", "frame.project(window) else"]
    {
        let branch = bridge.split_once(gate).unwrap().1.split_once("return Ok(None);").unwrap().0;
        assert!(
            branch.contains("discard_sync_resets(") && !branch.contains("complete_window_redraw(")
        );
    }
    // Exercise the same cleanup on a headless owner, without settling the frame or losing its causes.
    let (mut app, main, child) = owners();
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert!(window.renderer.is_none());
        let id = window.tab_states[0].active_pane;
        window.mark_redraw(RedrawCause::Input);
        window.panes[&id].sync_resets.store(5, Ordering::Relaxed);
        window.record_attempt_sync_resets();
        window.discard_sync_resets();
        assert!(window.redraw.attempt_sync_resets.is_empty());
        assert!(window.redraw.input_pending());
        assert_eq!(window.panes[&id].presented_sync_resets, 0);
    }
}
