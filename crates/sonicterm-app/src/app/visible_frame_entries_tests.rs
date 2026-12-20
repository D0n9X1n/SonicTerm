use super::visible_frame_tests::{next_pane_id, Direction, Grid, PaneTree, TabState};
use super::*;
use crate::app::{media::InlineMediaPool, tab_tree::HITS, PaneState};
use crate::lib_tests::CountAllocations;
use sonicterm_vt::vt::CaptureStagingPool;

const OUTER: Rect = Rect { x: 0.0, y: 0.0, w: 4096.0, h: 512.0 };

// Keep the active leaf away from the first slot in splits. Inactive tabs and zoomed-out
// siblings belong to the owner, but cannot contribute entries or require publications.
fn split_owner(child: bool, leaves: usize) -> (App, WindowId) {
    let mut app = App::new(Default::default(), Default::default(), Default::default())
        .with_capture_staging_pool(CaptureStagingPool::new())
        .with_inline_media_pool(InlineMediaPool::new());
    app.__test_seed_tab("main");
    let owner = if child {
        app.__test_seed_child_window(&["child"])
    } else {
        app.registry.main_window_id.unwrap()
    };
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.tabs.activate(0);
    let mut ids = vec![window.tab_states[0].active_pane];
    // At the inline limit, reserving by owner membership would spill for hidden tabs.
    let hidden = if leaves == 8 { 100 } else { 1 };
    for index in 1..leaves + hidden {
        let id = next_pane_id();
        let parser =
            Parser::new_with_staging_pool(Grid::new(8, 3), None, app.capture_staging_pool.clone());
        let pane = PaneState::new_with_media_pool(
            Arc::new(Mutex::new(parser)),
            None,
            &app.inline_media_pool,
        );
        window.panes.attach_new(id, pane);
        if index < leaves {
            let tab = &mut window.tab_states[0];
            assert!(tab.tree.split(ids[index / 2], Direction::Right, id));
            ids.push(id);
            tab.active_pane = id;
        } else {
            window.tabs.insert_inactive(window.tab_states.len(), crate::app::Tab::new("hidden"));
            window.tab_states.push(TabState::new(PaneTree::leaf(id), id));
        }
    }
    window.reconcile_display_views();
    assert_eq!(window.tab_states.len(), if leaves == 8 { 101 } else { 2 });
    assert_eq!(window.tabs.len(), window.tab_states.len());
    assert_hidden_unpublished(window);
    (app, owner)
}

fn assert_hidden_unpublished(window: &WindowState) {
    for tab in &window.tab_states[1..] {
        assert!(window.panes[&tab.active_pane].display_view().is_none());
    }
}

// Pair two hits on the same warm layout. Debug builds recompute the layout on both
// calls, so subtract allocation counts only; independent peaks are not additive.
fn measured_capture(window: &WindowState) -> (Option<DisplayFrame>, u64) {
    assert_hidden_unpublished(window);
    // Prime the independent debug check so the control and capture both reuse its buffers.
    visit_visible_layout(window, OUTER, |_| ()).unwrap();
    let hits = HITS.get();
    let control = CountAllocations::start();
    visit_visible_layout(window, OUTER, |_| ()).unwrap();
    let layout = control.count();
    drop(control);
    let counter = CountAllocations::start();
    let frame = DisplayFrame::capture(window, OUTER).unwrap();
    let calls = counter.count();
    drop(counter);
    assert_eq!(HITS.get() - hits, 2);
    assert_hidden_unpublished(window);
    (frame, calls.checked_sub(layout).unwrap())
}

// Inspect the first capture, not just warm allocation counts. Inline and oversized
// frames never need a home, even if the same window draws them repeatedly.
#[test]
fn display_frame_entries_create_a_home_only_for_reusable_spills() {
    use crate::app::redraw::RETAINED_PANES;
    for child in [false, true] {
        for visible in (1..=9).chain([RETAINED_PANES, RETAINED_PANES + 1]) {
            let (app, owner) = split_owner(child, visible);
            let window = &app.registry.windows[&owner];
            assert!(window.redraw.entry_home.get().is_none(), "cold child={child} panes={visible}");
            let reusable = (9..=RETAINED_PANES).contains(&visible);
            for attempt in 1..=3 {
                let frame = DisplayFrame::capture(window, OUTER).unwrap().unwrap();
                assert_eq!(frame.entries.len(), visible);
                assert_eq!(
                    window.redraw.entry_home.get().is_some(),
                    reusable,
                    "child={child} panes={visible} attempt={attempt}"
                );
                drop(frame);
                assert_eq!(window.redraw.entry_home.get().is_some(), reusable);
            }
        }
    }
}

/// Ready captures own one handle per displayed pane. A missing final seed must drop
/// every earlier handle. A warmed spill may retain storage but never a publication.
#[test]
fn display_frame_entries_allocate_by_visible_count_and_release_every_handle() {
    let control = CountAllocations::start();
    let cold = std::hint::black_box(vec![0_u64; 32]);
    assert_eq!(control.count(), 1);
    drop(control);
    drop(cold);
    let mut costs = Vec::new();
    for child in [false, true] {
        for leaves in [1, 2, 4, 8, 9, 16, 32] {
            let (mut app, owner) = split_owner(child, leaves);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let active = window.tab_states[0].active_pane;
            for zoom in [false, true] {
                if zoom {
                    assert!(window.tab_states[0].tree.toggle_zoom(active));
                    window.reconcile_display_views();
                    for id in window.tab_states[0].tree.leaves() {
                        assert_eq!(window.panes[&id].display_view().is_some(), id == active);
                    }
                }
                let expected = window.tab_states[0].tree.tree().layout(OUTER);
                assert_eq!(expected.len(), if zoom { 1 } else { leaves });
                let position = expected.iter().position(|&(id, _)| id == active).unwrap();
                assert_eq!(position == 0, zoom || leaves == 1);
                let views: Vec<_> = expected
                    .iter()
                    .map(|(id, _)| Arc::clone(window.panes[id].display_view().unwrap()))
                    .collect();
                let counts: Vec<_> = views.iter().map(Arc::strong_count).collect();
                drop(DisplayFrame::capture(window, OUTER).unwrap().unwrap());
                let (frame, ready) = measured_capture(window);
                let frame = frame.unwrap();
                assert_eq!((frame.tab_index, frame.active_pos), (0, position));
                assert!(frame.is_current(window));
                assert_eq!(frame.entries.len(), expected.len());
                assert_eq!(frame.entries.spilled(), expected.len() > 8);
                if expected.len() > 8 {
                    assert_eq!(frame.entries.capacity(), expected.len());
                }
                for (index, entry) in frame.entries.iter().enumerate() {
                    assert_eq!((entry.id, entry.rect), expected[index]);
                    assert!(Arc::ptr_eq(&entry.view, &views[index]));
                    assert_eq!(Arc::strong_count(&entry.view), counts[index] + 1);
                }
                drop(frame);
                assert!(views.iter().map(Arc::strong_count).eq(counts));
                let tail = expected.last().unwrap().0;
                window.panes.get_mut(&tail).unwrap().hide_display();
                let held: Vec<_> = views.iter().map(Arc::strong_count).collect();
                let (missing, pending) = measured_capture(window);
                assert!(missing.is_none());
                assert!(views.iter().map(Arc::strong_count).eq(held));
                costs.push((child, leaves, zoom, expected.len(), ready, pending));
                window.panes.get_mut(&tail).unwrap().activate_display();
            }
        }
    }
    for (child, leaves, zoom, visible, ready, pending) in costs {
        assert_eq!(
            (ready, pending),
            (0, 0),
            "child={child} leaves={leaves} zoom={zoom} visible={visible}"
        );
    }
}

// A concurrent lease needs separate storage. A failed tail and an unwind must both
// release the prefix, leaving at most one bounded empty spill for the next capture.
#[test]
fn display_frame_entries_reuse_after_rejection_and_unwind_but_not_while_lent() {
    use crate::app::redraw::RETAINED_PANES;
    for child in [false, true] {
        for visible in [9, 16, 32, RETAINED_PANES, RETAINED_PANES + 1] {
            let (mut app, owner) = split_owner(child, visible);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let first = DisplayFrame::capture(window, OUTER).unwrap().unwrap();
            let first_id = first.entries[0].id;
            let last_id = first.entries.last().unwrap().id;
            let view = Arc::clone(&first.entries[0].view);
            let owners = Arc::strong_count(&view);
            let (second, calls) = measured_capture(window);
            let second = second.unwrap();
            assert_eq!(calls, 1, "the held list cannot be overwritten");
            assert_ne!(first.entries.as_ptr(), second.entries.as_ptr());
            assert_eq!(Arc::strong_count(&view), owners + 1);
            drop(second);
            let expected = u64::from(visible > RETAINED_PANES);
            window.panes.get_mut(&last_id).unwrap().hide_display();
            for _ in 0..2 {
                let (pending, calls) = measured_capture(window);
                assert!(pending.is_none());
                assert_eq!(calls, expected, "pending child={child} panes={visible}");
                assert_eq!(Arc::strong_count(&view), owners);
            }
            window.panes.get_mut(&last_id).unwrap().activate_display();
            let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _frame = DisplayFrame::capture(window, OUTER).unwrap().unwrap();
                panic!("renderer abandoned the frame");
            }));
            assert!(unwind.is_err());
            assert_eq!(Arc::strong_count(&view), owners);
            let (restored, calls) = measured_capture(window);
            assert_eq!(calls, expected, "restored child={child} panes={visible}");
            assert_eq!(restored.unwrap().entries.len(), visible);
            assert_eq!(first.entries[0].id, first_id);
            assert!(Arc::ptr_eq(&view, &first.entries[0].view));
            drop(first);
            assert_eq!(Arc::strong_count(&view), owners - 1);
        }
    }
}

/// A warm layout must pick up a replacement publication without waiting for either
/// producer lock. Bound the self-lock regression in a subprocess on both storage paths.
#[cfg(any(windows, unix))]
#[test]
fn display_frame_entries_refresh_same_layout_with_busy_producers() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for leaves in [8, 9] {
            let (mut app, owner) = split_owner(child, leaves);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let first = DisplayFrame::capture(window, OUTER).unwrap().unwrap();
            let active = &first.entries[first.active_pos];
            let pane = window.panes.get_mut(&active.id).unwrap();
            pane.parser.lock().advance(b"fresh");
            crate::app::spawn_pane::publish_grid_change(
                &pane.output_generation,
                &pane.change_signal,
            );
            assert!(pane.adopt_display_view());
            assert_eq!(pane.display_key(), active.view.key());
            assert!(!first.is_current(window));
            let panes = [&window.panes[&first.entries[0].id], &window.panes[&active.id]];
            // Lock order: both parsers before either image store, through capture and validation.
            let parsers = panes.map(|pane| pane.parser.lock());
            let images = panes.map(|pane| pane.inline_images.lock());
            let (next, calls) = measured_capture(window);
            assert_eq!(calls, u64::from(leaves > 8));
            let next = next.unwrap();
            assert!(next.is_current(window));
            assert_eq!(next.active_pos, first.active_pos);
            assert_eq!(next.entries.len(), first.entries.len());
            for (old, new) in first.entries.iter().zip(&next.entries) {
                assert_eq!((old.id, old.rect), (new.id, new.rect));
                assert_eq!(Arc::ptr_eq(&old.view, &new.view), old.id != active.id);
            }
            let current = &next.entries[next.active_pos].view;
            assert_eq!(current.payload.grid.row_at_abs(0).unwrap()[0].ch, 'f');
            assert_eq!(active.view.payload.grid.row_at_abs(0).unwrap()[0].ch, ' ');
            drop(images);
            drop(parsers);
        }
    }
}

/// Keep the frame and optional result bounded on the redraw stack, independent of pane count.
#[cfg(target_pointer_width = "64")]
#[test]
fn display_frame_entries_bound_the_inline_frame_size() {
    assert!(std::mem::size_of::<DisplayFrame>() <= 384);
    assert!(std::mem::size_of::<Option<DisplayFrame>>() <= 384);
}

// Measure just the ticket list. These short grids keep first-draw damage inline; receipts,
// clearance storage and the clean retry's presentation baseline are outside the counter.
#[test]
fn projected_ticket_list_allocates_by_visible_count_on_first_and_clean_draws() {
    use crate::app::{frame_projection::ProjectedPane, redraw::FrameSettlement};
    use sonicterm_render_model::{AckRows, GridRead};

    let control = CountAllocations::start();
    let spill = std::hint::black_box(vec![0_u64; 32]);
    let positive = (control.count(), control.peak_bytes());
    drop(control);
    assert_eq!(positive, (1, std::mem::size_of_val(spill.as_slice())));
    drop(spill);

    let mut mismatches = Vec::new();
    for child in [false, true] {
        for visible in [1, 2, 3, 4, 5, 8, 9, 16, 32] {
            let (mut app, owner) = split_owner(child, visible);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let frame = DisplayFrame::capture(window, OUTER).unwrap().unwrap();
            let layout = window.tab_states[0].tree.tree().layout(OUTER);
            assert_eq!(frame.entries.len(), visible);
            assert_eq!(layout.len(), visible);
            let expected = if visible <= 2 {
                (0, 0)
            } else {
                (1, visible * std::mem::size_of::<ProjectedPane<'_>>())
            };
            for clean in [false, true] {
                let owners: Vec<_> = frame.entries.iter().map(ticket_owners).collect();
                let counter = CountAllocations::start();
                let result = frame.project(window);
                let cost = (counter.count(), counter.peak_bytes());
                drop(counter);
                if cost != expected {
                    mismatches.push((child, visible, clean, cost, expected));
                }
                #[cfg(target_pointer_width = "64")]
                assert!(std::mem::size_of_val(&result) <= 480);
                let projected = result.unwrap();
                #[cfg(target_pointer_width = "64")]
                assert!(std::mem::size_of_val(&projected) <= 480);
                assert_eq!(projected.len(), visible);
                let mut receipts = Vec::new();
                for (index, pane) in projected.iter().enumerate() {
                    let entry = &frame.entries[index];
                    assert_eq!((entry.id, entry.rect), layout[index]);
                    assert!(pane.belongs_to(entry));
                    let grid = &entry.view.payload.grid;
                    let rows = if clean { 0 } else { usize::from(grid.rows()) };
                    assert!(pane.ticket.damage.iter().eq(0..rows));
                    let (views, requests, weak) = owners[index];
                    assert_eq!(ticket_owners(entry), (views, requests, weak + 1));
                    let receipt = AckReceipt::from_read(
                        index,
                        entry.id,
                        GridRead::Frozen(grid),
                        AckRows::All,
                    );
                    assert!(pane.ticket.matches(&receipt));
                    receipts.push(receipt);
                }
                let mut posts = Vec::new();
                assert!(frame.settle_projected(
                    window,
                    projected,
                    FrameSettlement::Presented,
                    receipts,
                    |id, ticket| {
                        posts.push((id, ticket));
                        true
                    },
                ));
                assert_eq!(posts.len(), visible);
                for (index, (id, ticket)) in posts.into_iter().enumerate() {
                    let entry = &frame.entries[index];
                    assert_eq!(id, entry.id);
                    let pane = window.panes.get_mut(&id).unwrap();
                    assert!(pane.change_signal.take_local_view_wake(ticket));
                    pane.service_local_clearance(id);
                    assert!(!pane.publication.has_pending_clearance());
                    // The first settlement keeps one weak baseline. A clean settlement
                    // reuses it; neither attempt may retain an extra ticket or publication.
                    let (views, requests, weak) = owners[index];
                    assert_eq!(ticket_owners(entry), (views, requests, weak + usize::from(!clean)));
                }
                assert_hidden_unpublished(window);
            }
        }
    }
    assert!(mismatches.is_empty(), "(child, visible, clean, observed, expected): {mismatches:?}");
}

// A projected ticket borrows the publication and holds only a weak request identity.
fn ticket_owners(entry: &DisplayEntry) -> (usize, usize, usize) {
    let request = entry.view.request();
    (Arc::strong_count(&entry.view), Arc::strong_count(request), Arc::weak_count(request))
}

// Reject even a stale final binding before reserving spill storage. An abandoned valid
// attempt must also release every weak ticket, on either side of the inline boundary.
#[test]
fn projected_ticket_list_rejects_stale_tail_without_allocating_or_retaining_tickets() {
    for child in [false, true] {
        for visible in [2, 3, 32] {
            let (mut app, owner) = split_owner(child, visible);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let frame = DisplayFrame::capture(window, OUTER).unwrap().unwrap();
            let owners: Vec<_> = frame.entries.iter().map(ticket_owners).collect();
            let projected = frame.project(window).unwrap();
            assert_eq!(projected.len(), visible);
            drop(projected);
            assert!(frame.entries.iter().map(ticket_owners).eq(owners.iter().copied()));
            let tail = frame.entries.last().unwrap();
            window.panes[&tail.id].display_changed();
            assert!(!frame.is_current(window));
            let counter = CountAllocations::start();
            let rejected = frame.project(window);
            let cost = (counter.count(), counter.peak_bytes());
            drop(counter);
            assert!(rejected.is_none());
            assert_eq!(cost, (0, 0), "child={child} visible={visible}");
            assert!(frame.entries.iter().map(ticket_owners).eq(owners));
            assert_hidden_unpublished(window);
        }
    }
}

/// Count the whole validated layout hit, including the independent debug check rather
/// than subtracting it. Neither leaf IDs nor visible rectangles need fresh vectors.
#[test]
fn steady_redraw_layout_hits_reuse_leaf_and_rect_storage() {
    for child in [false, true] {
        let (app, owner) = split_owner(child, 2);
        let window = &app.registry.windows[&owner];
        let fresh = window.tab_states[0].tree.tree().layout(OUTER);
        let capture = || {
            visit_visible_layout(window, OUTER, |layout| {
                assert_eq!(layout.rects, fresh);
                assert_eq!(layout.active_pos, 1);
            })
            .unwrap()
        };
        capture();
        capture();
        let counter = CountAllocations::start();
        capture();
        let cost = (counter.count(), counter.peak_bytes());
        drop(counter);
        assert_eq!(cost, (0, 0), "child={child}");
    }
}
