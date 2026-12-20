//! Receipt routing at the boundary between a frozen window layout and its pane owners.

use super::*;
use crate::app::{
    frame_projection::{ProjectedPane, ProjectedSource},
    redraw::FrameSettlement,
};
use sonicterm_render_model::{AckRows, SnapshotSource};

fn start(child: bool) -> (App, WindowId, u64, u64, DisplayFrame) {
    let (mut app, owner, back, front, _) = visible_frame_tests::fixture(child, false);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    for id in [back, front] {
        let pane = window.panes.get_mut(&id).unwrap();
        pane.parser.lock().advance(b"one");
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.adopt_display_view());
        assert_eq!(pane.observed_output_generation, 0);
    }
    let frame = DisplayFrame::capture(window, outer()).unwrap().unwrap();
    (app, owner, back, front, frame)
}

fn outer() -> Rect {
    Rect::new(0.0, 0.0, 400.0, 120.0)
}

// Exercise the same single lend as the renderer, issuing receipts in visible order and
// omitting panes that a plan did not draw. No grid or borrowed slice escapes assembly.
fn receipts(
    panes: &[ProjectedPane<'_>],
    active: u64,
    rows: impl Fn(usize) -> Option<AckRows>,
) -> Vec<AckReceipt> {
    // The receipt fixture writes plain text with the default visible cursor and no palette.
    ProjectedSource {
        images: panes.iter().map(|_| Default::default()).collect(),
        panes,
        active,
        cursor_visible: true,
        search_return: None,
        broadcast: &BTreeSet::new(),
        scrollbar_alpha: &HashMap::new(),
    }
    .lend(|lent| {
        assert_eq!(lent.len(), 2);
        assert!(lent[1].is_active);
        lent.iter()
            .enumerate()
            .filter_map(|(index, pane)| {
                Some(AckReceipt::from_read(index, pane.id, pane.grid, rows(index)?))
            })
            .collect()
    })
}

// A frozen presentation and its pacing completion must agree on what reached the screen.
// Advance the real producer beyond the lease before sampling the scheduler, including a
// second synchronized reset. A missing receipt cannot be repaired with a live atomic read.
#[test]
fn frozen_completion_preserves_newer_output_and_credits_only_displayed_resets() {
    use crate::app::redraw::RedrawCause;
    use crate::app::spawn_pane::{publish_grid_change, sync_word_of};
    use std::sync::atomic::Ordering;

    for child in [false, true] {
        for outcome in [
            FrameSettlement::Presented,
            FrameSettlement::Cached,
            FrameSettlement::Settled,
            FrameSettlement::Failed,
        ] {
            let (mut app, owner, back, front, _) = start(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let advance = |pane: &crate::app::PaneState| {
                let mut parser = pane.parser.lock();
                parser.advance(b"\x1b[?2026hX\x1b[?2026l");
                let sync = parser.synchronized_output();
                pane.sync_resets.store(sync.resets, Ordering::Relaxed);
                pane.sync_word.store(sync_word_of(sync), Ordering::Release);
                drop(parser);
                publish_grid_change(&pane.output_generation, &pane.change_signal);
            };
            let pane = window.panes.get_mut(&front).unwrap();
            advance(pane);
            assert!(pane.adopt_display_view());
            let frame = DisplayFrame::capture(window, outer()).unwrap().unwrap();
            assert_eq!(frame.entries[1].view.output_generation, 2);
            assert_eq!(frame.entries[1].view.payload.facts.synchronized_output().resets, 1);
            advance(&window.panes[&front]);
            // Sample beyond the startup pacing interval without delaying the test thread.
            let at = window.last_render.max(window.stream_clock) + Duration::from_secs(1);
            window.mark_redraw(RedrawCause::Expose);
            assert!(app.begin_window_redraw(owner, at));
            assert!(app.registry.windows[&owner].redraw.attempt_sync_resets.contains(&(front, 2)));
            let snapshot = app.snapshot_projected_redraw_at(owner, &frame, at).unwrap();
            assert!(snapshot.panes.is_none(), "only presentation receipts prove output");
            let window = app.registry.windows.get_mut(&owner).unwrap();
            assert_eq!(window.redraw.attempt_sync_resets, [(back, 0), (front, 1)]);
            let projected = frame.project(window).unwrap();
            let drawn = receipts(&projected, front, |index| (index == 1).then_some(AckRows::All));
            frame.settle_projected(window, projected, outcome, drawn, |_, _| true);
            let completed = at + Duration::from_millis(1);
            app.finish_window_redraw(owner, &snapshot, outcome, completed);
            let window = &app.registry.windows[&owner];
            assert_eq!(window.last_render, completed);
            assert!(window.redraw.attempt_sync_resets.is_empty());
            assert_eq!(window.panes[&front].output_generation.load(Ordering::Acquire), 3);
            let observed = (
                window.panes[&front].observed_output_generation,
                window.panes[&back].observed_output_generation,
                window.panes[&front].presented_sync_resets,
            );
            let expected = match outcome {
                FrameSettlement::Presented => (2, 0, 1),
                FrameSettlement::Cached | FrameSettlement::Settled => (0, 0, 1),
                _ => (0, 0, 0),
            };
            assert_eq!(observed, expected, "child={child} outcome={outcome:?}");
            assert!(window.visible_output_advanced());
            // A new bracket after reset two must stay released until that reset is shown.
            let pane = &window.panes[&front];
            let sync = sonicterm_vt::vt::SyncState { set: true, epoch: 3, resets: 2 };
            let deadline = completed + Duration::from_millis(100);
            pane.sync_deadline_word.store(
                crate::app::spawn_pane::pack_sync_deadline(sync.epoch, deadline),
                Ordering::Relaxed,
            );
            pane.sync_word.store(sync_word_of(sync), Ordering::Release);
            assert!(pane.sync_hold_until(completed).is_none());
            assert!(!window.sync_defers(completed));
        }
    }
}

// Compare the two paths at the same scheduler boundary. A no-receipt presentation still
// settles window causes and arms a badge, but only guarded capture samples all live panes.
#[test]
fn frozen_completion_without_receipts_keeps_visible_and_hidden_output_pending() {
    use crate::app::redraw::{DueCause, RedrawCause};
    use sonicterm_ui::tabs::CommandStatus;
    use std::sync::atomic::Ordering;
    for child in [false, true] {
        for frozen in [false, true] {
            let (mut app, owner, back, front, frame) = start(child);
            app.tab_bar_visible = true;
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let hidden = window.tab_states[1].active_pane;
            let at = window.last_render.max(window.stream_clock) + Duration::from_secs(1);
            let until = at + Duration::from_secs(3);
            window.tabs.set_command_status(1, CommandStatus::Done { exit: Some(0), until });
            let badge = window.tabs.tabs()[1].id;
            window.panes[&hidden].output_generation.store(7, Ordering::Release);
            window.panes[&front].sync_resets.store(2, Ordering::Relaxed);
            window.mark_redraw(RedrawCause::Expose);
            assert!(app.begin_window_redraw(owner, at));
            let snapshot = if frozen {
                let snapshot = app.snapshot_projected_redraw_at(owner, &frame, at).unwrap();
                assert!(snapshot.panes.is_none());
                let window = app.registry.windows.get_mut(&owner).unwrap();
                let projected = frame.project(window).unwrap();
                frame.settle_projected(
                    window,
                    projected,
                    FrameSettlement::Presented,
                    Vec::new(),
                    |_, _| panic!("no rows drawn"),
                );
                snapshot
            } else {
                let snapshot = app.snapshot_window_redraw_at(owner, at).unwrap();
                assert_eq!(snapshot.panes.as_ref().unwrap().len(), 3);
                snapshot
            };
            assert_eq!(
                app.redraw_due
                    .iter()
                    .filter(|work| work.owner == Some(owner)
                        && work.deadline == until
                        && matches!(work.cause, DueCause::CommandBadge { tab, .. } if tab == badge))
                    .count(),
                1
            );
            assert!(app.registry.windows[&owner].redraw.attempt_started.is_some());
            app.finish_window_redraw(owner, &snapshot, FrameSettlement::Presented, at);
            let window = &app.registry.windows[&owner];
            assert!(!window.redraw.has_pending());
            assert!(window.redraw.attempt_started.is_none());
            let observed =
                [back, front, hidden].map(|id| window.panes[&id].observed_output_generation);
            assert_eq!(observed, if frozen { [0, 0, 0] } else { [1, 1, 7] });
            assert_eq!(window.panes[&front].presented_sync_resets, if frozen { 0 } else { 2 });
        }
    }
}

// An obsolete lease cannot start the attempt timer, enqueue work, or spend admission's
// provisional reset credit. The retained-capacity check also covers large abandoned layouts.
#[test]
fn frozen_completion_refuses_invalid_owners_before_scheduler_side_effects() {
    use crate::app::redraw::{RedrawCause, RETAINED_PANES};
    use sonicterm_ui::tabs::CommandStatus;
    for fault in ["wrong window", "tab", "key", "new view"] {
        let (mut app, source, _, front, frame) = start(false);
        let owner = if fault == "wrong window" {
            app.__test_seed_child_window(&["peer", "other"])
        } else {
            source
        };
        app.tab_bar_visible = true;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let at = window.last_render.max(window.stream_clock) + Duration::from_secs(1);
        window.mark_redraw(RedrawCause::Expose);
        window.tabs.set_command_status(
            1,
            CommandStatus::Done { exit: Some(0), until: at + Duration::from_secs(3) },
        );
        assert!(app.begin_window_redraw(owner, at));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let active = window.tab_states[window.tabs.active_index()].active_pane;
        let previous = window.panes[&active].presented_sync_resets;
        let causes = window.redraw.attempt_causes;
        window.redraw.attempt_sync_resets = vec![(active, 9); RETAINED_PANES + 1];
        match fault {
            "wrong window" => assert_ne!(source, owner),
            "tab" => window.tabs.activate(1),
            "key" => window.panes[&front].display_changed(),
            "new view" => {
                let pane = window.panes.get_mut(&front).unwrap();
                crate::app::spawn_pane::publish_grid_change(
                    &pane.output_generation,
                    &pane.change_signal,
                );
                assert!(pane.adopt_display_view());
            }
            _ => unreachable!(),
        }
        window.mark_redraw(RedrawCause::Output);
        let due = app.redraw_due.len();
        assert!(app.snapshot_projected_redraw_at(owner, &frame, at).is_none(), "{fault}");
        assert_eq!(app.redraw_due.len(), due);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert_eq!(window.redraw.attempt_causes, causes);
        assert!(window.redraw.attempt_started.is_none());
        assert_eq!(window.redraw.attempt_sync_resets.capacity(), 0);
        window.credit_sync_resets(true);
        assert_eq!(window.panes[&active].presented_sync_resets, previous);
    }
}

// A valid but older projection cannot undo a reset already observed by another attempt.
// Replace a large provisional list and check that a tiny visible set frees its excess.
#[test]
fn frozen_completion_keeps_prior_reset_progress_and_releases_excess_capacity() {
    use crate::app::redraw::{RedrawCause, RETAINED_PANES};
    let (mut app, owner, _, front, frame) = start(false);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let at = window.last_render.max(window.stream_clock) + Duration::from_secs(1);
    window.mark_redraw(RedrawCause::Expose);
    assert!(app.begin_window_redraw(owner, at));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.panes.get_mut(&front).unwrap().presented_sync_resets = 5;
    window.redraw.attempt_sync_resets = vec![(front, 9); RETAINED_PANES + 1];
    let snapshot = app.snapshot_projected_redraw_at(owner, &frame, at).unwrap();
    let credits = &app.registry.windows[&owner].redraw.attempt_sync_resets;
    assert!(credits.capacity() <= RETAINED_PANES);
    assert_eq!(credits.len(), 2);
    app.finish_window_redraw(owner, &snapshot, FrameSettlement::Cached, at);
    assert_eq!(app.registry.windows[&owner].panes[&front].presented_sync_resets, 5);
}

// A newer live backlog must not become observed merely because a different pane presented.
// Hold both resources across projection and settlement, then drain only the posted tickets.
#[test]
fn frozen_settlement_routes_sparse_receipts_and_keeps_the_newer_generation_pending() {
    for child in [false, true] {
        let (mut app, owner, back, front, frame) = start(child);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let pane = &window.panes[&front];
        let parser = Arc::clone(&pane.parser);
        let images = Arc::clone(&pane.inline_images);
        let mut live = parser.lock();
        let media = images.lock();
        live.advance(b"two");
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        let projected = frame.project(window).unwrap();
        let drawn = receipts(&projected, front, |index| (index == 1).then_some(AckRows::All));
        let mut posts = Vec::new();
        frame.settle_projected(
            window,
            projected,
            FrameSettlement::Presented,
            drawn,
            |pane_id, ticket| {
                posts.push((pane_id, ticket));
                true
            },
        );
        assert_eq!(window.panes[&front].observed_output_generation, 1);
        assert_eq!(window.panes[&back].observed_output_generation, 0);
        assert!(window.visible_output_advanced());
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].0, front);
        assert!(live.grid().is_row_dirty(1));
        drop(media);
        drop(live);
        app.handle_local_view_released(front, posts[0].1);
        let live = parser.lock();
        assert!(live.grid().is_row_dirty(0));
        assert!(!live.grid().is_row_dirty(1));
    }
}

// The ledger belongs to the pane, not the window attempt: a retry retains undrawn rows,
// and a failed or cached call cannot retire either its damage or its output generation.
#[test]
fn frozen_settlement_remembers_partial_coverage_only_after_a_real_present() {
    for child in [false, true] {
        let (mut app, owner, back, front, frame) = start(child);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        for outcome in [FrameSettlement::Failed, FrameSettlement::Cached, FrameSettlement::Settled]
        {
            let projected = frame.project(window).unwrap();
            let drawn = receipts(&projected, front, |_| Some(AckRows::All));
            frame.settle_projected(window, projected, outcome, drawn, |_, _| {
                panic!("not presented")
            });
            assert_eq!(window.panes[&front].observed_output_generation, 0);
        }
        let projected = frame.project(window).unwrap();
        assert!(projected[1].ticket.damage.contains(1));
        let drawn = receipts(&projected, front, |index| {
            Some(if index == 0 { AckRows::All } else { AckRows::Rows([1].into_iter().collect()) })
        });
        let mut posts = Vec::new();
        frame.settle_projected(window, projected, FrameSettlement::Presented, drawn, |id, _| {
            posts.push(id);
            true
        });
        assert_eq!(posts, [back, front]);
        assert_eq!(window.panes[&back].observed_output_generation, 1);
        assert_eq!(window.panes[&front].observed_output_generation, 0);
        let retry = frame.project(window).unwrap();
        assert_eq!(retry[1].ticket.damage.iter().collect::<Vec<_>>(), [0, 2]);
        let drawn = receipts(&retry, front, |index| {
            (index == 1).then(|| AckRows::Rows([0, 2].into_iter().collect()))
        });
        frame.settle_projected(window, retry, FrameSettlement::Presented, drawn, |_, _| {
            panic!("already queued")
        });
        assert_eq!(window.panes[&front].observed_output_generation, 1);
        assert!(frame.project(window).unwrap()[1].ticket.damage.is_empty());
    }
}

// A duplicate, invalid or mismatched layout receipt cannot stand in for a real draw.
// Changing the active layout after assembly also invalidates the old frame as a whole.
#[test]
fn frozen_settlement_rejects_invalid_batches_and_stale_layouts() {
    for fault in [
        "duplicate",
        "index",
        "id",
        "zoom",
        "round trip",
        "reversed",
        "focus",
        "tab",
        "newer attempt",
    ] {
        let (mut app, owner, back, front, frame) = start(false);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let projected = frame.project(window).unwrap();
        // A valid first receipt must not spend its credit before the bad tail is detected.
        let mut drawn = receipts(&projected, front, |_| Some(AckRows::All));
        match fault {
            "duplicate" => drawn.push(drawn[1].clone()),
            "index" => drawn[1].index = usize::MAX,
            "id" => drawn[1].pane_id = back,
            "zoom" => assert!(window.tab_states[0].tree.toggle_zoom(front)),
            "round trip" => {
                assert!(window.tab_states[0].tree.toggle_zoom(front));
                assert!(window.tab_states[0].tree.toggle_zoom(front));
            }
            "reversed" => drawn.reverse(),
            "focus" => window.tab_states[0].active_pane = back,
            "tab" => {
                window.tabs.activate(1);
            }
            "newer attempt" => drop(frame.project(window).unwrap()),
            _ => unreachable!(),
        }
        frame.settle_projected(window, projected, FrameSettlement::Presented, drawn, |_, _| {
            panic!("{fault}")
        });
        assert_eq!(window.panes[&front].observed_output_generation, 0, "{fault}");
        assert!(!window.panes[&front].publication.has_pending_clearance());
        assert_eq!(window.panes[&back].observed_output_generation, 0, "{fault}");
        if matches!(fault, "zoom" | "round trip" | "tab" | "focus") {
            assert!(frame.project(window).is_none());
        }
    }
}

// An abandoned attempt has a matching first pane but stale second pane. Validate the
// whole batch against the submitted views, not the live producer and not just the IDs.
#[test]
fn frozen_settlement_rejects_receipts_from_a_different_lend_before_any_credit() {
    let (mut app, owner, back, front, abandoned) = start(false);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let stale = receipts(&abandoned.project(window).unwrap(), front, |_| Some(AckRows::All));
    let pane = window.panes.get_mut(&front).unwrap();
    pane.parser.lock().advance(b"later");
    crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.adopt_display_view());
    let frame = DisplayFrame::capture(window, outer()).unwrap().unwrap();
    let projected = frame.project(window).unwrap();
    let current = receipts(&projected, front, |_| Some(AckRows::All));
    assert_eq!(stale[0], current[0]);
    assert_ne!(stale[1].revision, current[1].revision);
    let mut posts = Vec::new();
    frame.settle_projected(window, projected, FrameSettlement::Presented, stale, |id, _| {
        posts.push(id);
        true
    });
    assert_eq!(
        (
            window.panes[&back].observed_output_generation,
            window.panes[&front].observed_output_generation
        ),
        (0, 0)
    );
    assert!(posts.is_empty());
    let retry = frame.project(window).unwrap();
    assert!(retry.iter().all(|pane| !pane.ticket.damage.is_empty()));
    let drawn = receipts(&retry, front, |_| Some(AckRows::All));
    frame.settle_projected(window, retry, FrameSettlement::Presented, drawn, |id, _| {
        posts.push(id);
        true
    });
    assert_eq!(posts, [back, front]);
    assert_eq!(
        (
            window.panes[&back].observed_output_generation,
            window.panes[&front].observed_output_generation
        ),
        (1, 2)
    );
}

// Returning to the same tab or focus does not authorize an earlier presentation. Keep
// the pane publications unchanged to isolate the activation and topology stamps.
#[test]
fn frozen_settlement_rejects_return_to_same_tab_or_focus() {
    let mut observed = Vec::new();
    for switch_tab in [true, false] {
        let (mut app, owner, back, front, frame) = start(false);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let projected = frame.project(window).unwrap();
        let drawn = receipts(&projected, front, |_| Some(AckRows::All));
        if switch_tab {
            window.tabs.activate(1);
            window.tabs.activate(0);
        } else {
            for pane_id in [back, front] {
                let change = window.begin_pane_focus_change(pane_id).unwrap();
                window.finish_pointer_pane_focus_change(change);
            }
        }
        assert_eq!(window.tabs.active_index(), frame.tab_index);
        assert_eq!(window.tab_states[0].active_pane, front);
        assert_eq!(window.tab_states[0].tree.revision(), frame.tree_revision);
        for entry in &frame.entries {
            assert!(entry.current(&window.panes[&entry.id]));
        }
        frame.settle_projected(window, projected, FrameSettlement::Presented, drawn, |_, _| true);
        observed.push((
            switch_tab,
            window.panes[&front].observed_output_generation,
            frame.project(window).is_some(),
        ));
    }
    assert_eq!(observed, [(true, 0, false), (false, 0, false)]);
}

// Updating a single projection after assembly rejects just that receipt. The other pane's
// matching ticket must still retire, without a parser probe or waiting for a replacement.
#[test]
fn frozen_settlement_rejects_superseded_sibling_without_losing_foreground_credit() {
    for change in ["output", "staged", "adopted", "retired"] {
        let (mut app, owner, back, front, frame) = start(true);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let projected = frame.project(window).unwrap();
        let drawn = receipts(&projected, front, |_| Some(AckRows::All));
        let pane = window.panes.get_mut(&back).unwrap();
        let previous = &frame.entries[0].view;
        match change {
            "output" => {
                pane.parser.lock().advance(b"more");
                crate::app::spawn_pane::publish_grid_change(
                    &pane.output_generation,
                    &pane.change_signal,
                );
                assert!(pane.adopt_display_view());
                assert_eq!(pane.display_key(), previous.key());
                assert!(!Arc::ptr_eq(pane.display_view().unwrap(), previous));
            }
            "staged" => {
                pane.display_changed();
                assert_ne!(pane.display_key(), previous.key());
                assert!(Arc::ptr_eq(pane.display_view().unwrap(), previous));
            }
            "adopted" => {
                pane.display_changed();
                assert!(pane.adopt_display_view());
            }
            "retired" => pane.retire_display(),
            _ => unreachable!(),
        }
        let mut posts = Vec::new();
        frame.settle_projected(window, projected, FrameSettlement::Presented, drawn, |id, _| {
            posts.push(id);
            true
        });
        assert_eq!(posts, [front], "{change}");
        assert_eq!(window.panes[&back].observed_output_generation, 0);
        assert_eq!(window.panes[&front].observed_output_generation, 1);
        assert!(frame.project(window).is_none());
    }
}

// A later ledger rejecting a current lease must not revoke the first pane's outstanding
// ticket. Seed the second ledger with its sibling's identity without changing either view.
#[test]
fn direct_projection_preserves_first_ticket_when_second_ledger_rejects() {
    use crate::app::frame_damage::{DirtyClearance, ReceiptCoverage};
    use sonicterm_render_model::GridRead;

    for child in [false, true] {
        let (mut app, owner, back, front, frame) = start(child);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let view = &frame.entries[0].view;
        let first = &mut window.panes.get_mut(&back).unwrap().display.damage;
        let ticket = first.begin(0, back, view).unwrap();
        let second = &mut window.panes.get_mut(&front).unwrap().display.damage;
        assert!(second.begin(1, back, view).is_some());
        assert!(frame.is_current(window));
        assert!(frame.project(window).is_none());

        let first = &mut window.panes.get_mut(&back).unwrap().display.damage;
        let receipt =
            AckReceipt::from_read(0, back, GridRead::Frozen(&view.payload.grid), AckRows::All);
        let coverage = first.settle(
            ticket,
            view,
            FrameSettlement::Presented,
            receipt,
            &DirtyClearance::default(),
        );
        assert_eq!(
            coverage,
            ReceiptCoverage::Complete { output_generation: view.output_generation },
            "child={child}"
        );
    }
}

// A hidden or retired pane must release the actual presentation ledger. Probe with the
// retained old view first, so a changed demand cannot mask a stale ledger on reactivation.
#[test]
fn frozen_settlement_releases_damage_identity_on_hide_and_retirement() {
    for retire in [false, true] {
        let (mut app, owner, _, front, frame) = start(false);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let projected = frame.project(window).unwrap();
        let drawn = receipts(&projected, front, |_| Some(AckRows::All));
        frame.settle_projected(window, projected, FrameSettlement::Presented, drawn, |_, _| true);
        assert!(frame.project(window).unwrap()[1].ticket.damage.is_empty());
        let pane = window.panes.get_mut(&front).unwrap();
        if retire {
            pane.retire_display();
        } else {
            pane.hide_display();
        }
        let test = pane.display.damage.begin(1, front, &frame.entries[1].view).unwrap();
        assert_eq!(test.damage.iter().collect::<Vec<_>>(), [0, 1, 2]);
        assert!(frame.project(window).is_none());
        if !retire {
            window.panes.get_mut(&front).unwrap().activate_display();
            assert!(frame.project(window).is_none());
            let fresh = DisplayFrame::capture(window, outer()).unwrap().unwrap();
            assert_eq!(
                fresh.project(window).unwrap()[1].ticket.damage.iter().collect::<Vec<_>>(),
                [0, 1, 2]
            );
        }
    }
}

// A busy first leaf must not delay an updated second leaf. The renderer receives the real
// frozen source while admission has already seen a newer reset than the displayed one.
#[test]
fn projected_callback_presents_the_active_leaf_without_sampling_its_busy_sibling() {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    use crate::app::redraw::redraw_dispatch_tests::{
        at_ms, counters_of, fake_now, set_fake_now, test_base,
    };
    use crate::app::redraw::RedrawCause;
    use crate::app::spawn_pane::{process_pane_vt_batch_and_publish, PaneVtHandles, SyncLatch};
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use std::sync::atomic::Ordering;

    for child in [false, true] {
        let (mut app, owner, back, front, _) = start(child);
        let admitted = test_base();
        let completed = at_ms(admitted, 7);
        set_fake_now(admitted);
        app.__test_set_dispatch_clock(fake_now);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.redraw.frame_counters = Some(Default::default());
        let parser = Arc::clone(&window.panes[&back].parser);
        let images = Arc::clone(&window.panes[&back].inline_images);
        let mut busy = parser.lock();
        busy.advance(b"\rB");
        let active = window.panes.get_mut(&front).unwrap();
        let handles = PaneVtHandles::from_pane_state(active);
        let advance = |bytes: &[u8]| {
            process_pane_vt_batch_and_publish(
                &handles,
                bytes,
                None,
                &mut None,
                &mut SyncLatch::default(),
                None,
                |_| panic!("plain text and synchronized output owe no replies"),
            );
        };
        active.inline_images.lock()[0].col = 2;
        advance(b"\x1b[?2026h\rF\x1b[?2026l");
        assert!(active.adopt_display_view());
        let frame = DisplayFrame::capture(window, outer()).unwrap().unwrap();
        advance(b"\x1b[?2026h\rL\x1b[?2026l");
        window.mark_redraw(RedrawCause::Expose);
        let totals = Arc::new(DispatchTotals::default());
        let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
        assert!(app.admit_published_redraw(owner, front, frame.entries[1].view.key()));
        assert_eq!(
            app.registry.windows[&owner].redraw.attempt_sync_resets,
            [(back, 0), (front, 2)]
        );
        let mut calls = 0;
        let mut posts = Vec::new();
        let outcome = app
            .present_projected(
                owner,
                &frame,
                &BTreeSet::from([back]),
                &HashMap::from([(front, 0.75)]),
                |app, source: ProjectedSource<'_>| {
                    calls += 1;
                    let window = &app.registry.windows[&owner];
                    assert!(window.redraw.attempt_started.is_some());
                    // A writer after collection cannot change this lend's list.
                    let mut writing = images.try_lock().unwrap();
                    writing.clear();
                    assert!(busy.grid().is_row_dirty(0) && writing.is_empty());
                    assert_eq!(window.redraw.attempt_sync_resets, [(back, 0), (front, 1)]);
                    assert_eq!(source.panes.len(), 2);
                    assert!(source
                        .panes
                        .iter()
                        .zip(&frame.entries)
                        .all(|(pane, entry)| pane.belongs_to(entry)));
                    let receipt = source.lend(|lent| {
                        let [background, foreground] = lent else {
                            panic!("both visible leaves required")
                        };
                        assert_eq!([background.id, foreground.id], [back, front]);
                        assert!(!background.is_active && foreground.is_active);
                        assert!(
                            background.is_broadcast_participant
                                && !foreground.is_broadcast_participant
                        );
                        assert_eq!(
                            [background.scrollbar_alpha, foreground.scrollbar_alpha],
                            [0.0, 0.75]
                        );
                        assert_eq!(background.grid.row_at_abs(0).unwrap()[0].ch, 'o');
                        assert_eq!(foreground.grid.row_at_abs(0).unwrap()[0].ch, 'F');
                        assert_eq!(background.inline_images[0].id, back);
                        assert_eq!(foreground.inline_images[0].col, 2);
                        assert!(lent.iter().all(|pane| pane.live_damage.unwrap().contains(0)));
                        AckReceipt::from_read(1, front, foreground.grid, AckRows::All)
                    });
                    set_fake_now(completed);
                    FrameOutcome { outcome: PresentOutcome::Presented, receipts: vec![receipt] }
                },
                |id, ticket| {
                    posts.push((id, ticket));
                    true
                },
            )
            .unwrap()
            .expect("current projection");
        drop(scope);
        assert!(matches!(outcome, PresentOutcome::Presented));
        assert_eq!((calls, posts.len()), (1, 1));
        assert_eq!(posts[0].0, front);
        assert_eq!((totals.locks.load(Ordering::Relaxed), totals.wait.snapshot().count()), (0, 0));
        let counters = counters_of(&app, owner);
        assert_eq!(
            (counters.attempts, counters.presented, counters.parser_lock_wait.count()),
            (1, 1, 0)
        );
        let window = &app.registry.windows[&owner];
        assert_eq!(
            (window.last_render, window.stream_clock, window.redraw.last_present),
            (completed, completed, Some(completed))
        );
        assert!(
            window.redraw.attempt_started.is_none() && window.redraw.attempt_sync_resets.is_empty()
        );
        assert!(!window.redraw.cause_pending(RedrawCause::Expose));
        assert_eq!(window.panes[&back].observed_output_generation, 0);
        assert!(!window.panes[&back].publication.has_pending_clearance());
        window.panes[&back]
            .change_signal
            .reader_released(|_| panic!("no background capture retry"));
        let active = &window.panes[&front];
        assert_eq!((active.observed_output_generation, active.presented_sync_resets), (2, 1));
        assert_eq!(active.output_generation.load(Ordering::Acquire), 3);
        assert!(active.publication.has_pending_clearance());
        assert!(active.parser.lock().grid().is_row_dirty(1));
        drop(busy);
        app.handle_local_view_released(front, posts[0].1);
        let live = app.registry.windows[&owner].panes[&front].parser.lock();
        assert!(live.grid().is_row_dirty(0), "the newer row must survive the posted receipt");
        assert!(!live.grid().is_row_dirty(1));
    }
}

// Each native outcome must reach the scheduler once, after the callback returns. A retry
// keeps the exact typed reason and its own cause, but never commits damage or live resets.
#[test]
fn projected_callback_completes_typed_nonpresentations_once_for_both_owners() {
    use crate::app::redraw::redraw_dispatch_tests::{
        at_ms, counters_of, fake_now, set_fake_now, test_base,
    };
    use crate::app::redraw::{DueCause, RedrawCause};
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome, SkipReason, SurfaceRetryReason};
    use sonicterm_ui::tabs::CommandStatus;
    use std::sync::atomic::Ordering;

    for (child, future) in [(false, false), (false, true), (true, false), (true, true)] {
        for outcome in [
            PresentOutcome::Skipped(SkipReason::Unchanged),
            PresentOutcome::CachedReblit,
            PresentOutcome::Failed(anyhow::anyhow!("presentation failed")),
            PresentOutcome::AtlasRetry,
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout),
            PresentOutcome::SurfaceRetry(SurfaceRetryReason::Outdated),
        ] {
            let expected = FrameSettlement::of(&outcome);
            let (mut app, owner, back, front, frame) = start(child);
            // Both deadlines are far ahead of wall time. Only the dispatch clock sees
            // the first as expired, and the second expires before renderer completion.
            app.tab_bar_visible = true;
            let admitted = test_base() + Duration::from_secs(86_400);
            let until = if future { at_ms(admitted, 5) } else { admitted };
            let completed = at_ms(admitted, 11);
            set_fake_now(admitted);
            app.__test_set_dispatch_clock(fake_now);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let badge = window.tabs.tabs()[1].id;
            window.tabs.set_command_status(1, CommandStatus::Done { exit: Some(0), until });
            window.redraw.frame_counters = Some(Default::default());
            window.panes[&front].sync_resets.store(9, Ordering::Relaxed);
            window.mark_redraw(RedrawCause::Expose);
            assert!(app.admit_published_redraw(owner, front, frame.entries[1].view.key()));
            let mut calls = 0;
            let returned = app
                .present_projected(
                    owner,
                    &frame,
                    &BTreeSet::new(),
                    &HashMap::new(),
                    |app, source: ProjectedSource<'_>| {
                        calls += 1;
                        assert!(app.registry.windows[&owner].redraw.attempt_started.is_some());
                        let mut deadlines = app.redraw_due.iter().filter_map(|work| {
                            (work.owner == Some(owner)
                                && matches!(work.cause, DueCause::CommandBadge { tab, .. } if tab == badge))
                                .then_some(work.deadline)
                        });
                        assert_eq!(deadlines.next(), future.then_some(until));
                        assert_eq!(deadlines.next(), None, "one wake per future badge");
                        // Even a valid receipt for every active row is powerless without a present.
                        let stray = source.lend(|lent| {
                            assert_eq!(lent.len(), 2);
                            let active = &lent[1];
                            assert!(active.is_active && active.id == front);
                            assert_eq!(active.dirty_live_rows(), [0, 1, 2]);
                            AckReceipt::from_read(1, front, active.grid, AckRows::All)
                        });
                        set_fake_now(completed);
                        FrameOutcome { outcome, receipts: vec![stray] }
                    },
                    |_, _| panic!("no presented rows"),
                ).unwrap()
                .expect("the renderer ran");
            assert_eq!(FrameSettlement::of(&returned), expected);
            let counters = counters_of(&app, owner);
            assert_eq!((calls, counters.attempts), (1, 1));
            assert_eq!(
                counters.presented
                    + counters.cached
                    + counters.settled
                    + counters.retry
                    + counters.surface_retry
                    + counters.stopped
                    + counters.failed,
                1
            );
            let window = &app.registry.windows[&owner];
            let redraw = &window.redraw;
            assert_eq!((window.last_render, window.stream_clock), (completed, completed));
            assert_eq!(
                redraw.last_present,
                (expected == FrameSettlement::Cached).then_some(completed)
            );
            assert!(redraw.attempt_started.is_none() && redraw.attempt_causes.is_none());
            assert!(redraw.attempt_sync_resets.is_empty());
            let atlas = expected == FrameSettlement::Retry(RedrawCause::AtlasRetry);
            let surface = matches!(expected, FrameSettlement::SurfaceRetry(_));
            assert_eq!(redraw.cause_pending(RedrawCause::AtlasRetry), atlas);
            assert_eq!(redraw.cause_pending(RedrawCause::SurfaceRetry), surface);
            assert_eq!(
                redraw.timeout_pending,
                expected == FrameSettlement::SurfaceRetry(SurfaceRetryReason::Timeout)
            );
            assert_eq!(
                redraw.surface_recovery_pending,
                expected == FrameSettlement::SurfaceRetry(SurfaceRetryReason::Outdated)
            );
            assert_eq!(
                redraw.cause_pending(RedrawCause::Expose),
                atlas || surface || expected == FrameSettlement::Failed
            );
            if let PresentOutcome::Failed(error) = returned {
                assert_eq!(error.to_string(), "presentation failed");
            }
            for id in [back, front] {
                let pane = &window.panes[&id];
                assert_eq!((pane.observed_output_generation, pane.presented_sync_resets), (0, 0));
                assert!(!pane.publication.has_pending_clearance());
            }
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let retry = frame.project(window).unwrap();
            assert_eq!(retry[1].ticket.damage.iter().collect::<Vec<_>>(), [0, 1, 2]);
        }
    }
}

// A stale sibling invalidates the whole call before a dispatch-clock read, ticket, or
// renderer invocation. Admission's live reset list must not escape to another attempt.
#[test]
fn projected_callback_rejects_stale_frames_before_clock_or_renderer() {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now, test_base};
    use crate::app::redraw::RedrawCause;
    use std::sync::atomic::Ordering;

    for child in [false, true] {
        let (mut app, owner, back, front, frame) = start(child);
        set_fake_now(test_base());
        app.__test_set_dispatch_clock(fake_now);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let clocks = (window.last_render, window.stream_clock, window.redraw.last_present);
        window.panes[&front].sync_resets.store(7, Ordering::Relaxed);
        window.mark_redraw(RedrawCause::Expose);
        assert!(app.admit_published_redraw(owner, front, frame.entries[1].view.key()));
        let window = &app.registry.windows[&owner];
        assert!(window.redraw.attempt_sync_resets.contains(&(front, 7)));
        window.panes[&back].display_changed();
        app.__test_set_dispatch_clock(|| panic!("a rejected lease must not read the clock"));
        let returned = app
            .present_projected(
                owner,
                &frame,
                &BTreeSet::new(),
                &HashMap::new(),
                |_, _| panic!("stale frame reached the renderer"),
                |_, _| panic!("stale frame posted a clearance"),
            )
            .unwrap();
        app.__test_set_dispatch_clock(fake_now);
        assert!(returned.is_none());
        let window = &app.registry.windows[&owner];
        assert_eq!((window.last_render, window.stream_clock, window.redraw.last_present), clocks);
        assert!(window.redraw.attempt_started.is_none());
        assert!(window.redraw.attempt_sync_resets.is_empty());
        assert!(window.redraw.cause_pending(RedrawCause::Expose));
        assert_eq!(window.panes[&front].presented_sync_resets, 0);
        assert_eq!(window.panes[&front].observed_output_generation, 0);
    }
}

// Raw try_lock misses do not appear in DispatchTotals. Reject direct probes, guarded
// collection and live cursor flags; require one published cursor sample and one completion.
#[test]
fn projected_callback_has_no_direct_probe_or_guarded_fallback() {
    let (_, code) = crate::app::source_scan_support::code_views(include_str!("visible_frame.rs"));
    let (_, method) = code.split_once("fn present_projected(").expect("shared App bridge");
    let (body, _) = method.split_once("\n    }\n").expect("impl method boundary");
    let compact: String = body.split_whitespace().collect();
    for forbidden in [
        "Instant::now",
        ".parser",
        ".inline_images",
        ".try_lock",
        ".lock(",
        ".probe(",
        ".try_collect",
        ".output_generation.load(",
        ".cursor_visible.load(",
        ".cursor_steady.load(",
        "sample_frame_cursor(",
        "window_blinks(",
        ".sync_resets.load(",
        ".adopt_display_view",
        ".service_local_view",
        ".snapshot_window_redraw",
        ".finish_window_redraw(",
        ".complete_attempt(",
    ] {
        assert!(!compact.contains(forbidden), "bridge bypass: {forbidden}");
    }
    for required in [
        ".dispatch_now(",
        ".snapshot_projected_redraw_at(",
        "sample_published_cursor(",
        ".project(",
        "FrameSettlement::of(",
        ".settle_projected(",
        ".complete_window_redraw(",
    ] {
        assert_eq!(compact.matches(required).count(), 1, "{required}");
    }
}
