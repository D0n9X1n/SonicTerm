//! Scrollbar window interaction and bounded redraw contracts.

use super::super::scrollbar_visibility_tests::*;
use super::*;
use crate::app::{
    next_pane_id, redraw::RedrawCause, tab_tree::RECT_HITS,
    window_state::window_redraw_requests_for, Grid, Mutex, PaneState, Parser,
};
use sonicterm_cfg::keymap::Direction;
use sonicterm_ui::pane::Rect;
use std::sync::Arc;

// Split the headless tree without launching shells. Read a fresh layout for the oracle,
// leaving the production rectangle cache to the cursor path.
fn hover_layout(child: bool, count: usize) -> (App, WindowId, Vec<(u64, Rect)>) {
    let (mut app, owner, first, outer) = edge_band_app(child);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let tree = &mut window.tab_states[0].tree;
    let mut ids = vec![first];
    while ids.len() < count {
        let pane_id = next_pane_id();
        assert!(tree.split(ids[ids.len() / 2], Direction::Right, pane_id));
        let parser = Parser::new_with_staging_pool(
            Grid::new(2, 1),
            None,
            Arc::clone(&app.capture_staging_pool),
        );
        window.panes.attach_new(
            pane_id,
            PaneState::new_with_media_pool(
                Arc::new(Mutex::new(parser)),
                None,
                &app.inline_media_pool,
            ),
        );
        ids.push(pane_id);
    }
    let rects = tree.tree().layout(outer);
    assert_eq!(rects.len(), count);
    (app, owner, rects)
}

fn gutter(rect: Rect) -> (f32, f32) {
    (rect.x + rect.w - 5.0, rect.y + rect.h / 2.0)
}

/// Keep capture, fixture growth and assertions outside the measured geometry-to-alpha path.
fn allocation_cost<Value>(action: impl FnOnce() -> Value) -> (Value, u64, usize) {
    let counter = crate::lib_tests::CountAllocations::start();
    let value = std::hint::black_box(action());
    (value, counter.count(), counter.peak_bytes())
}

/// The result map and (above four visible panes) the pruning set are separate allocations.
/// The set dies before the map is built, so a geometry copy cannot hide in their combined size.
#[test]
fn frame_scrollbar_geometry_allocates_only_the_map_and_large_pruning_set() {
    use std::collections::HashSet;
    let start = Instant::now();
    let now = start + IDLE + FRAME;
    let outer = Rect::new(11.0, 17.0, 2048.0, 480.0);
    let mut costs = Vec::new();
    for child in [false, true] {
        for count in [1, 4, 5, 32] {
            let (mut app, owner, panes) = hover_layout(child, count);
            let active = panes[count - 1].0;
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.tab_states[0].active_pane = active;
            for zoom in [false, true] {
                let window = app.registry.windows.get_mut(&owner).unwrap();
                let tree = &mut window.tab_states[0].tree;
                if zoom {
                    assert!(tree.toggle_zoom(active));
                }
                let layout = tree.tree().layout(outer);
                let expected_rects: Vec<_> =
                    layout.iter().map(|&(id, rect)| (id, rect.x, rect.y, rect.w, rect.h)).collect();
                let sources = if child {
                    app.child_visible_frame_sources(owner, outer)
                } else {
                    app.main_visible_frame_sources(outer)
                }
                .unwrap();
                assert_eq!(sources.active_id(), active);
                assert_eq!(sources.active_pos, layout.len() - 1);
                assert!(sources.scrollbar_rects().eq(expected_rects.iter().copied()));
                let visible = layout.len();
                assert_eq!(visible, if zoom { 1 } else { count });
                let (map, map_count, map_peak) = allocation_cost(|| {
                    let mut map = HashMap::with_capacity(visible);
                    for &(id, _) in &layout {
                        map.insert(id, 1.0_f32);
                    }
                    map
                });
                assert_eq!((map.len(), map_count), (visible, 1));
                let (ids, set_count, set_peak) =
                    allocation_cost(|| layout.iter().map(|&(id, _)| id).collect::<HashSet<_>>());
                assert_eq!((ids.len(), set_count), (visible, 1));
                let budget = if visible > 4 {
                    (map_count + set_count, map_peak.max(set_peak))
                } else {
                    (map_count, map_peak)
                };
                let vis = &mut app.registry.windows.get_mut(&owner).unwrap().scrollbar_vis;
                // Warm every pane, including zoom-hidden siblings. The extra stale ID must
                // disappear without changing the active drag or a sibling's fade.
                *vis = panes.iter().map(|&(id, _)| (id, settled_visible(start))).collect();
                vis.insert(next_pane_id(), settled_visible(start));
                let mut oracle = vis.clone();
                let mode = ScrollbarMode::Auto;
                let motion = ScrollbarMotion::Animated;
                let cursor = (-1.0, -1.0);
                let expected = update_and_collect(
                    &mut oracle,
                    &expected_rects,
                    cursor,
                    active,
                    Some(active),
                    mode,
                    motion,
                    now,
                );
                let (alphas, allocations, peak) = allocation_cost(|| {
                    update_and_collect_iter(
                        vis,
                        sources.scrollbar_rects(),
                        cursor,
                        sources.active_id(),
                        Some(active),
                        mode,
                        motion,
                        now,
                        HashMap::new(),
                    )
                });
                assert_eq!(alphas, expected);
                assert_eq!(*vis, oracle);
                assert_eq!(vis.len(), visible);
                assert_eq!(alphas[&active], 1.0);
                for &(id, _) in &layout {
                    assert_eq!(is_animating(&vis[&id], mode, motion), id != active);
                }
                costs.push((child, count, zoom, budget, (allocations, peak)));

                // An inactive drag cannot keep its bar visible. A real gutter crossing on the
                // active pane must still retarget it in the same captured coordinate system.
                let edge = gutter(layout[sources.active_pos].1);
                let drag = Some(panes[0].0);
                let later = now + FRAME;
                let (next, allocations, peak) = allocation_cost(|| {
                    update_and_collect_iter(
                        vis,
                        sources.scrollbar_rects(),
                        edge,
                        active,
                        drag,
                        mode,
                        motion,
                        later,
                        HashMap::new(),
                    )
                });
                let expected = update_and_collect(
                    &mut oracle,
                    &expected_rects,
                    edge,
                    active,
                    drag,
                    mode,
                    motion,
                    later,
                );
                assert_eq!(next, expected);
                assert_eq!(*vis, oracle);
                assert_eq!(vis[&active].last_active, Some(later));
                if visible > 1 {
                    assert!(next[&panes[0].0] < alphas[&panes[0].0]);
                }
                costs.push((child, count, zoom, budget, (allocations, peak)));
            }
        }
    }
    assert!(
        costs.iter().all(|&(_, _, _, budget, actual)| actual.0 == budget.0 && actual.1 <= budget.1),
        "(child, panes, zoom, budget, actual) in allocations and peak bytes: {costs:?}"
    );
}

// Measure both production cursor entry points, not the pure hover helper. The first away
// move must allocate registry entries; subsequent crossings reuse those and the cached layout.
#[test]
fn warm_cursor_hover_reuses_geometry_in_main_and_child() {
    let costs = [false, true].map(|child| {
        [1, 2, 4].map(|count| {
            let (mut app, owner, rects) = hover_layout(child, count);
            // A split's first gutter is internal; the whole-window edge cannot stand in for it.
            let (pane, rect) = rects[0];
            let edge = gutter(rect);
            let away = (rect.x + rect.w / 2.0, edge.1);
            // Warm the headless redraw counter's own per-window map outside the measurement.
            app.registry.windows[&owner].request_window_redraw();
            app.registry.windows.get_mut(&owner).unwrap().scrollbar_vis = HashMap::new();
            let measure = |app: &mut App, point, expected| {
                let counter = crate::lib_tests::CountAllocations::start();
                let result = std::hint::black_box(hover_to(app, owner, child, point));
                let allocations = counter.count();
                drop(counter);
                assert_eq!(result, expected, "child={child} panes={count} point={point:?}");
                allocations
            };
            assert!(measure(&mut app, away, (0, false)) > 0);
            assert_eq!(app.registry.windows[&owner].scrollbar_vis.len(), count);
            let hits = RECT_HITS.with(std::cell::Cell::get);
            let entry = measure(&mut app, edge, (1, true));
            let entered = app.registry.windows[&owner].scrollbar_vis[&pane];
            assert!(entered.mouse_near_right_edge && entered.last_active.is_some());
            assert_eq!(entered.target, 1.0);
            let steady = measure(&mut app, edge, (0, false));
            assert_eq!(app.registry.windows[&owner].scrollbar_vis[&pane], entered);
            present(&mut app, owner, pane);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.scrollbar_vis.get_mut(&pane).unwrap().last_active = Some(at(2, Instant::now()));
            let exit = measure(&mut app, away, (1, true));
            assert_eq!(app.registry.windows[&owner].scrollbar_vis[&pane].target, 0.0);
            assert_eq!(RECT_HITS.with(std::cell::Cell::get) - hits, 3);
            [entry, steady, exit]
        })
    });
    assert_eq!(costs, [[[0; 3]; 3]; 2], "[main, child] × [1, 2, 4] × [entry, steady, exit]");
}

// Above four panes pruning may allocate one ID set. Measure that set independently so
// a single, larger geometry copy cannot pass merely by replacing the set allocation.
#[test]
fn warm_large_cursor_hover_allocates_at_most_the_pruning_set() {
    use crate::lib_tests::CountAllocations;
    use std::collections::HashSet;

    let costs = [false, true].map(|child| {
        [5, 8].map(|count| {
            let (mut app, owner, rects) = hover_layout(child, count);
            let (pane, rect) = rects[count - 1];
            let edge = gutter(rect);
            let away = (rect.x + rect.w / 2.0, edge.1);
            app.registry.windows[&owner].request_window_redraw();
            assert_eq!(hover_to(&mut app, owner, child, away), (0, false));

            let counter = CountAllocations::start();
            let ids: HashSet<_> = rects.iter().map(|&(id, _)| id).collect();
            let budget = (counter.count(), counter.peak_bytes());
            drop(counter);
            assert_eq!(budget.0, 1);
            assert!(budget.1 > 0);
            assert_eq!(ids.len(), count);
            let hits = RECT_HITS.with(std::cell::Cell::get);
            let measure = |app: &mut App, point, expected| {
                let counter = CountAllocations::start();
                let result = std::hint::black_box(hover_to(app, owner, child, point));
                let cost = (counter.count(), counter.peak_bytes());
                drop(counter);
                assert_eq!(result, expected, "child={child} panes={count} point={point:?}");
                cost
            };
            let entry = measure(&mut app, edge, (1, true));
            let window = &app.registry.windows[&owner];
            assert!(window.scrollbar_vis[&pane].mouse_near_right_edge);
            assert_eq!(window.scrollbar_vis.keys().copied().collect::<HashSet<_>>(), ids);
            let steady = measure(&mut app, edge, (0, false));
            present(&mut app, owner, pane);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            window.scrollbar_vis.get_mut(&pane).unwrap().last_active = Some(at(2, Instant::now()));
            let exit = measure(&mut app, away, (1, true));
            assert_eq!(app.registry.windows[&owner].scrollbar_vis[&pane].target, 0.0);
            assert_eq!(RECT_HITS.with(std::cell::Cell::get) - hits, 3);
            (budget, [entry, steady, exit])
        })
    });
    assert!(
        costs.iter().flatten().all(|(budget, moves)| {
            moves.iter().all(|&(count, bytes)| count <= budget.0 && bytes <= budget.1)
        }),
        "[main, child] × [5, 8] (set, [entry, steady, exit]) allocations and peak bytes: {costs:?}"
    );
}

// The two viewport overrides differ. A move must use just the addressed window's cursor,
// retarget before asking it once, and leave the other window's registry and causes untouched.
#[test]
fn cursor_hover_uses_only_its_owner_and_ignores_fixed_modes() {
    let (mut app, main, main_pane, main_rect) = edge_band_app(false);
    let child = app.__test_seed_child_window(&["child"]);
    let child_pane = app.__test_child_active_pane(child).unwrap();
    let child_rect = Rect::new(80.0, 60.0, 420.0, 180.0);
    assert!(app.__test_set_child_pane_viewport(child, child_rect, 10.0, 20.0));
    for (owner, other, pane, rect) in
        [(main, child, main_pane, main_rect), (child, main, child_pane, child_rect)]
    {
        let is_child = owner == child;
        let peer = &app.registry.windows[&other];
        let untouched = (peer.scrollbar_vis.clone(), peer.redraw.snapshot());
        let before = window_redraw_requests_for(&app.registry.windows[&owner]);
        for mode in [ScrollbarMode::Never, ScrollbarMode::Always] {
            app.config.appearance.scrollbar = mode;
            assert_eq!(hover_to(&mut app, owner, is_child, gutter(rect)), (0, false));
            assert!(app.registry.windows[&owner].scrollbar_vis.is_empty());
        }
        app.config.appearance.scrollbar = ScrollbarMode::Auto;
        let cause = app.registry.windows[&owner].redraw.cause_generation(RedrawCause::Scrollbar);
        assert_eq!(hover_to(&mut app, owner, is_child, gutter(rect)), (1, true));
        let window = &app.registry.windows[&owner];
        assert_eq!(window.scrollbar_vis[&pane].target, 1.0);
        assert_eq!(window.redraw.cause_generation(RedrawCause::Scrollbar), cause + 1);
        assert_eq!(window_redraw_requests_for(window), before + 1);
        let peer = &app.registry.windows[&other];
        assert_eq!((peer.scrollbar_vis.clone(), peer.redraw.snapshot()), untouched);
    }
}

// A tree revision and an outer-rectangle change each invalidate cached gutters. Zoom hides
// siblings, and restoring a large layout must still process the last pane beyond four.
#[test]
fn cursor_hover_tracks_large_layout_zoom_resize_and_drag() {
    for child in [false, true] {
        let (mut app, owner, rects) = hover_layout(child, 5);
        let (first, first_rect) = rects[0];
        let (last, last_rect) = rects[4];
        assert_eq!(hover_to(&mut app, owner, child, gutter(last_rect)), (1, true));
        assert_eq!(app.registry.windows[&owner].scrollbar_vis.len(), 5);
        assert!(app.registry.windows[&owner].scrollbar_vis[&last].mouse_near_right_edge);
        present(&mut app, owner, last);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert!(window.tab_states[0].tree.toggle_zoom(first));
        assert_eq!(hover_to(&mut app, owner, child, gutter(first_rect)), (0, false));
        let window = &app.registry.windows[&owner];
        assert_eq!(window.scrollbar_vis.len(), 1);
        assert!(!window.scrollbar_vis[&first].mouse_near_right_edge);
        assert_eq!(hover_to(&mut app, owner, child, gutter(last_rect)), (1, true));
        present(&mut app, owner, first);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let expired = at(2, Instant::now());
        window.scrollbar_vis.get_mut(&first).unwrap().last_active = Some(expired);
        window.begin_scrollbar_drag(drag_state(first), ScrollbarMode::Auto, Instant::now());
        let wider = Rect::new(0.0, 0.0, 1200.0, 480.0);
        if child {
            assert!(app.__test_set_child_pane_viewport(owner, wider, 10.0, 20.0));
        } else {
            assert!(app.__test_set_main_pane_viewport(wider, 10.0, 20.0));
        }
        // The old edge is now text. Leaving it changes the flag, but the drag still holds alpha.
        assert_eq!(hover_to(&mut app, owner, child, gutter(last_rect)), (0, true));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert_eq!(window.scrollbar_vis[&first].target, 1.0);
        assert_eq!(window.scrollbar_vis[&first].last_active, Some(expired));
        assert!(window.end_scrollbar_drag(ScrollbarMode::Auto, Instant::now()));
        assert_eq!(window.scrollbar_vis[&first].target, 0.0);
        present(&mut app, owner, first);
        assert!(app.registry.windows.get_mut(&owner).unwrap().tab_states[0]
            .tree
            .toggle_zoom(first));
        assert_eq!(hover_to(&mut app, owner, child, gutter(wider)), (1, true));
        let window = &app.registry.windows[&owner];
        assert_eq!(window.scrollbar_vis.len(), 5);
        assert!(window.scrollbar_vis[&last].mouse_near_right_edge);
    }
}

// A missing renderer and viewport, an absent tab state, or a closed owner must not prune
// the last valid registry or generate a redraw from an empty layout.
#[test]
fn cursor_hover_skips_missing_geometry_tabs_and_windows() {
    for child in [false, true] {
        let (mut app, owner, pane, rect) = edge_band_app(child);
        assert_eq!(hover_to(&mut app, owner, child, gutter(rect)), (1, true));
        present(&mut app, owner, pane);
        let before = app.registry.windows[&owner].scrollbar_vis.clone();
        if child {
            app.registry.windows.get_mut(&owner).unwrap().test_pane_viewport = None;
        } else {
            app.testing.test_viewport_override = None;
        }
        assert_eq!(hover_to(&mut app, owner, child, AWAY), (0, false));
        assert_eq!(app.registry.windows[&owner].scrollbar_vis, before);
        // Restore geometry to isolate the absent-tab check from the no-renderer branch.
        if child {
            assert!(app.__test_set_child_pane_viewport(owner, rect, 10.0, 20.0));
        } else {
            assert!(app.__test_set_main_pane_viewport(rect, 10.0, 20.0));
        }
        app.registry.windows.get_mut(&owner).unwrap().tab_states.clear();
        assert_eq!(hover_to(&mut app, owner, child, AWAY), (0, false));
        assert_eq!(app.registry.windows[&owner].scrollbar_vis, before);
    }
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.config.appearance.scrollbar = ScrollbarMode::Auto;
    assert!(!app.refresh_scrollbar_hover_from_cursor());
    assert!(!app.refresh_scrollbar_hover_from_cursor_in_child(WindowId::dummy()));
}

#[test]
fn focus_loss_during_a_drag_and_a_drag_cancel_each_start_a_fade() {
    // Both paths end a drag without a button release; the bar was last active
    // two seconds ago, so ending the hold must start its fade, not leave it shown.
    for cancel in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        app.config.appearance.scrollbar = ScrollbarMode::Auto;
        let pane = app.__test_seed_tab("drag");
        let main = app.registry.main_window_id.expect("seeded main window");
        let started = at(2, Instant::now());
        let window = app.registry.windows.get_mut(&main).unwrap();
        window.scrollbar_drag = Some(drag_state(pane));
        let mut state = ScrollbarVisState::new(started);
        note_activity(&mut state, started);
        retarget(&mut state, ScrollbarMode::Auto, true, started);
        state.alpha = 1.0;
        window.scrollbar_vis.insert(pane, state);
        if cancel {
            app.cancel_drag_session();
        } else {
            app.handle_window_focus_changed(main, false);
        }
        let window = &app.registry.windows[&main];
        assert!(window.scrollbar_drag.is_none(), "cancel {cancel}");
        let state = window.scrollbar_vis[&pane];
        assert_eq!(state.target, 0.0, "cancel {cancel}: the hold ended");
        assert!(state.transition_start.is_some_and(|start| start > started));
        assert_eq!(state.alpha, 1.0, "cancel {cancel}: an animated bar fades, it does not snap");
        assert!(is_animating(&state, ScrollbarMode::Auto, ScrollbarMotion::Animated));
    }
}

#[test]
fn snap_mode_and_the_software_path_still_snap() {
    // Degraded presentation keeps assigning targets at once: shown on activity,
    // hidden in one step at the idle deadline, and the deadline is consumed.
    assert_eq!(window_scrollbar_motion(None, true), ScrollbarMotion::Snap);
    let active = Instant::now();
    let mut state = ScrollbarVisState::new(active);
    note_activity(&mut state, active);
    retarget(&mut state, ScrollbarMode::Auto, false, active);
    let shown = active + Duration::from_millis(1);
    assert_eq!(tick(&mut state, ScrollbarMode::Auto, false, ScrollbarMotion::Snap, shown), 1.0);
    let deadline = active + IDLE;
    let mut vis = HashMap::from([(1, state)]);
    assert!(expire_due_idle(&mut vis, ScrollbarMode::Auto, None, ScrollbarMotion::Snap, deadline));
    assert_eq!(vis[&1].alpha, 0.0);
    assert!(vis[&1].idle_consumed);
    assert!(!is_animating(&vis[&1], ScrollbarMode::Auto, ScrollbarMotion::Snap));
    assert_eq!(next_idle_deadline(&vis, ScrollbarMode::Auto, None), None);
}

#[test]
fn a_held_scrollbar_arms_no_idle_deadline() {
    // Edge hover and a drag hold the bar visible, so neither contributes a
    // deadline and expiry leaves the held bar alone.
    let active = Instant::now();
    let later = active + Duration::from_secs(10);
    let mut vis = HashMap::from([(1, settled_visible(active))]);
    vis.get_mut(&1).unwrap().mouse_near_right_edge = true;
    assert_eq!(next_idle_deadline(&vis, ScrollbarMode::Auto, None), None);
    assert!(!expire_due_idle(
        &mut vis,
        ScrollbarMode::Auto,
        None,
        ScrollbarMotion::Animated,
        later
    ));
    vis.get_mut(&1).unwrap().mouse_near_right_edge = false;
    assert_eq!(next_idle_deadline(&vis, ScrollbarMode::Auto, Some(1)), None);
    assert!(!expire_due_idle(
        &mut vis,
        ScrollbarMode::Auto,
        Some(1),
        ScrollbarMotion::Animated,
        later
    ));
    let state = vis[&1];
    assert!(!state.idle_consumed);
    assert_eq!((state.alpha, state.target), (1.0, 1.0));
}

#[test]
fn two_hover_show_hide_cycles_each_end_hidden() {
    // The first hover is held past the idle window; the second leaves 200 ms
    // after entry, so only its deadline can hide it. Each entry arms a deadline
    // and each cycle comes to rest hidden with no deadline left.
    let mut vis = HashMap::new();
    let mut now = Instant::now();
    for hover_ms in [700u64, 200] {
        assert!(update_hover_states(&mut vis, &[PANE], NEAR_EDGE, ScrollbarMode::Auto, None, now));
        let entry = now;
        assert_eq!(vis[&1].last_active, Some(entry));
        assert!(!vis[&1].idle_consumed, "hover {hover_ms}: entry arms a deadline");
        now = drive_to_rest(&mut vis, NEAR_EDGE, now);
        assert_eq!(vis[&1].alpha, 1.0, "hover {hover_ms}: shown while held");
        now = now.max(entry + Duration::from_millis(hover_ms));
        assert!(update_hover_states(&mut vis, &[PANE], AWAY, ScrollbarMode::Auto, None, now));
        assert_eq!(next_idle_deadline(&vis, ScrollbarMode::Auto, None), Some(entry + IDLE));
        now = drive_to_rest(&mut vis, AWAY, now);
        let state = vis[&1];
        assert_eq!(state.alpha, 0.0, "hover {hover_ms}: the cycle ends hidden");
        assert!(state.idle_consumed);
        assert_eq!(next_idle_deadline(&vis, ScrollbarMode::Auto, None), None);
        now += Duration::from_secs(1);
    }
}

#[test]
fn every_scrollbar_target_input_write_is_followed_by_a_retarget() {
    // The target is stored, not recomputed per frame, so a write to a target
    // input (drag, edge hover, activity) that skips `retarget` leaves the
    // stored target stale: a release that never fades, or a deadline that
    // never arms. Every such write must be followed by a retarget in the same
    // function, and the inventory pins every site so a new one is reviewed.
    const PATTERNS: [&str; 5] = [
        "scrollbar_drag = ",
        "scrollbar_drag.take()",
        "mouse_near_right_edge = ",
        "last_active = ",
        "note_activity(",
    ];
    let mut found: Vec<(String, &str, usize)> = Vec::new();
    for (name, text) in production_sources() {
        let lines: Vec<&str> = text.lines().collect();
        for pattern in PATTERNS {
            let mut site_count = 0;
            for (index, line) in lines.iter().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//")
                    || !line.contains(pattern)
                    || line.contains("fn note_activity(")
                {
                    continue;
                }
                let opener = lines[..index].iter().rev().find(|prior| opens_function(prior));
                if pattern == "last_active = "
                    && opener.is_some_and(|open| open.contains("fn note_activity("))
                {
                    // `note_activity` is the activity operation itself.
                    continue;
                }
                let end = lines[index + 1..]
                    .iter()
                    .position(|next| opens_function(next))
                    .map_or(lines.len(), |offset| index + 1 + offset);
                let rest = lines[index..end].join("\n");
                assert!(
                    ["retarget(", "retarget_panes(", "retarget_scrollbars("]
                        .iter()
                        .any(|call| rest.contains(call)),
                    "{name}:{}: `{pattern}` is not followed by a retarget",
                    index + 1
                );
                site_count += 1;
            }
            if site_count > 0 {
                found.push((name.clone(), pattern, site_count));
            }
        }
    }
    found.sort();
    let expected: Vec<(String, &str, usize)> = vec![
        ("app/scrollbar_visibility.rs".into(), "mouse_near_right_edge = ", 3),
        ("app/scrollbar_visibility.rs".into(), "note_activity(", 3),
        ("app/scrollbar_visibility_window.rs".into(), "scrollbar_drag = ", 1),
        ("app/scrollbar_visibility_window.rs".into(), "scrollbar_drag.take()", 1),
    ];
    assert_eq!(found, expected);
}

#[test]
fn releasing_a_settled_drag_over_text_requests_the_fade_frame_in_main_and_child() {
    // The reviewer's sequence: a drag held past the idle window is released
    // over plain text with nothing else pending. The release retargets the bar
    // to hidden while it is still drawn, so it must ask its own window for a
    // frame, or the bar stays shown. Both release handlers end the drag through
    // `end_scrollbar_drag`; the handlers themselves need a native event loop.
    for child in [false, true] {
        let (mut app, window_id, pane, before) = settled_drag(child);
        let release = Instant::now();
        assert!(app
            .registry
            .windows
            .get_mut(&window_id)
            .unwrap()
            .end_scrollbar_drag(ScrollbarMode::Auto, release));
        let window = &app.registry.windows[&window_id];
        let state = window.scrollbar_vis[&pane];
        assert_eq!((state.alpha, state.target), (1.0, 0.0), "child {child}");
        assert!(window.redraw.request_in_flight, "child {child}: the release requested a frame");
        assert_ne!(window.redraw.snapshot(), before, "child {child}: a scrollbar cause is marked");
        frames_until_settled(&mut app, window_id, pane, release + FRAME);
        assert_eq!(
            app.registry.windows[&window_id].scrollbar_vis[&pane].alpha, 0.0,
            "child {child}"
        );
    }
    for handler in [include_str!("window_pointer.rs"), include_str!("child_window_pointer.rs")] {
        assert!(handler.replace("\r\n", "\n").contains(".end_scrollbar_drag("));
    }
}

#[test]
fn focus_loss_and_a_drag_cancel_request_the_fade_frame() {
    // Both end a settled drag without a release; each must wake the window.
    for cancel in [false, true] {
        let (mut app, window_id, pane, before) = settled_drag(false);
        if cancel {
            app.cancel_drag_session();
        } else {
            app.handle_window_focus_changed(window_id, false);
        }
        let window = &app.registry.windows[&window_id];
        assert!(window.scrollbar_drag.is_none(), "cancel {cancel}");
        assert_eq!(window.scrollbar_vis[&pane].target, 0.0, "cancel {cancel}");
        assert!(window.redraw.request_in_flight, "cancel {cancel}: a frame was requested");
        assert_ne!(window.redraw.snapshot(), before, "cancel {cancel}");
    }
}

#[test]
fn an_overdue_expiry_reports_a_pane_still_fading_toward_an_earlier_target() {
    // The target already went to 0 (by a release or a frame) but no frame
    // ran. The overdue deadline must still report the pane as needing a frame.
    let active = Instant::now();
    let mut state = settled_visible(active);
    let late = active + IDLE + Duration::from_millis(200);
    assert!(retarget(&mut state, ScrollbarMode::Auto, false, late));
    let mut vis = HashMap::from([(1, state)]);
    assert!(expire_due_idle(&mut vis, ScrollbarMode::Auto, None, ScrollbarMotion::Animated, late));
    assert!(vis[&1].idle_consumed);
    assert!(!expire_due_idle(&mut vis, ScrollbarMode::Auto, None, ScrollbarMotion::Animated, late));
}

#[test]
fn every_scrollbar_retarget_caller_wakes_its_window() {
    // A retarget can leave alpha short of its target with no frame coming.
    // The pure helpers that retarget may be called only from other pure helpers
    // in this module, from window methods that then call
    // `wake_scrollbar_if_animating`, or from the three paths that request their
    // own frame: idle expiry (the deadline service) and the two render paths.
    // Both the public slice entry and the borrowed layout traversal can retarget a bar.
    const RETARGETING: [&str; 9] = [
        "retarget(",
        "retarget_panes(",
        "note_pane_activity(",
        "update_hover_states(",
        "update_hover_states_iter(",
        "clear_hover_states(",
        "expire_due_idle(",
        "update_and_collect(",
        "update_and_collect_iter(",
    ];
    const OWN_FRAME: [(&str, &str); 3] = [
        ("app/event_loop_wait.rs", "expire_due_idle("),
        ("app/window_event.rs", "update_and_collect_iter("),
        ("app/child_window_redraw.rs", "update_and_collect_iter("),
    ];
    let mut method_sites = Vec::new();
    for (name, text) in production_sources() {
        let lines: Vec<&str> = text.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") || line.contains("fn ") {
                continue;
            }
            for callee in RETARGETING {
                let hit = line.match_indices(callee).any(|(at, _)| {
                    !line[..at].ends_with(|character: char| {
                        character.is_alphanumeric() || character == '_'
                    })
                });
                if !hit {
                    continue;
                }
                let opener_at = lines[..index].iter().rposition(|prior| opens_function(prior));
                let opener = opener_at.map_or("", |at| lines[at]);
                let free_function = !opener.starts_with(' ');
                if OWN_FRAME.contains(&(name.as_str(), callee)) {
                    continue;
                }
                if name == "app/scrollbar_visibility.rs" && free_function {
                    continue;
                }
                assert!(!free_function, "{name}:{}: `{callee}` outside a window method", index + 1);
                let end = lines[index + 1..]
                    .iter()
                    .position(|next| opens_function(next))
                    .map_or(lines.len(), |offset| index + 1 + offset);
                let body = lines[opener_at.unwrap()..end].join("\n");
                assert!(
                    body.contains("wake_scrollbar_if_animating()"),
                    "{name}:{}: `{callee}` in a method that never wakes its window",
                    index + 1
                );
                method_sites.push(format!("{name}:{callee}"));
            }
        }
    }
    method_sites.sort();
    assert_eq!(
        method_sites,
        [
            "app/scrollbar_visibility_window.rs:clear_hover_states(",
            "app/scrollbar_visibility_window.rs:note_pane_activity(",
            "app/scrollbar_visibility_window.rs:retarget_panes(",
            "app/scrollbar_visibility_window.rs:update_hover_states_iter(",
        ]
    );
}

#[test]
fn crossing_the_edge_band_asks_for_one_redraw_each_way_in_main_and_child() {
    // The redraw-request counters measure this path, so an edge crossing must
    // ask once, through the window's scrollbar wake, not once more through a
    // second request. Leaving after the idle window starts the fade: one ask.
    // Leaving within it keeps the bar shown, draws nothing new, and asks nothing.
    for child in [false, true] {
        let (mut app, window_id, pane, rect) = edge_band_app(child);
        let row_y = rect.y + rect.h / 2.0;
        let edge = (rect.x + rect.w - 5.0, row_y);
        let away = (rect.x + rect.w / 2.0, row_y);
        assert_eq!(hover_to(&mut app, window_id, child, away), (0, false), "child {child}");

        assert_eq!(hover_to(&mut app, window_id, child, edge), (1, true), "child {child}: entry");
        present(&mut app, window_id, pane);
        let state =
            app.registry.windows.get_mut(&window_id).unwrap().scrollbar_vis.get_mut(&pane).unwrap();
        state.last_active = Some(at(2, Instant::now()));
        assert_eq!(hover_to(&mut app, window_id, child, away), (1, true), "child {child}: exit");
        assert_eq!(app.registry.windows[&window_id].scrollbar_vis[&pane].target, 0.0);

        present(&mut app, window_id, pane);
        assert_eq!(
            hover_to(&mut app, window_id, child, edge),
            (1, true),
            "child {child}: re-entry"
        );
        present(&mut app, window_id, pane);
        assert_eq!(
            hover_to(&mut app, window_id, child, away),
            (0, true),
            "child {child}: an exit within the idle window changes nothing drawn"
        );
    }
}

/// The two-pane opacity table must not allocate on another draw. Alternate the active
/// drag and replace one pane at equal cardinality to catch stale IDs or cached values.
#[test]
fn steady_redraw_scrollbar_table_reuses_capacity_and_refreshes_values() {
    let mut vis = HashMap::new();
    let now = Instant::now();
    let mut costs = Vec::new();
    let mut spare = HashMap::new();
    for (pass, active) in [1, 2, 1, 3].into_iter().enumerate() {
        let peer = if active == 1 { 2 } else { 1 };
        let panes = [active, peer].map(|id| (id, 0.0, 0.0, 100.0, 100.0));
        let (alpha, calls, bytes) = allocation_cost(|| {
            update_and_collect_iter(
                &mut vis,
                panes.into_iter(),
                (-1.0, -1.0),
                active,
                Some(active),
                ScrollbarMode::Auto,
                ScrollbarMotion::Snap,
                now,
                spare,
            )
        });
        assert_eq!(alpha.len(), 2);
        assert_eq!(alpha[&active], 1.0);
        assert_eq!(alpha[&peer], 0.0);
        assert_eq!(vis.len(), 2);
        spare = recycle_alpha(alpha);
        assert!(spare.is_empty());
        if pass == 0 {
            assert!(calls > 0);
        } else {
            costs.push((calls, bytes));
        }
    }
    assert_eq!(costs, [(0, 0); 3]);
}

/// Hash table capacity can exceed the requested count. A sparse, oversized
/// table is discarded; a small one keeps only its allocation, not the pane ID.
#[test]
fn steady_redraw_scrollbar_capacity_is_bounded_even_for_one_entry() {
    let limit = crate::app::redraw::RETAINED_PANES;
    for requested in [2, limit + 1] {
        let mut table = HashMap::with_capacity(requested);
        table.insert(7, 0.5);
        let capacity = table.capacity();
        let (empty, calls, bytes) = allocation_cost(|| recycle_alpha(table));
        assert!(empty.is_empty());
        assert_eq!((calls, bytes), (0, 0));
        assert_eq!(empty.capacity(), if requested > limit { 0 } else { capacity });
    }
}
