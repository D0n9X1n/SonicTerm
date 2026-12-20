//! Focused-pane strip facts belong to the displayed publication, not to later live output.

use super::*;
use crate::app::{
    media::InlineMediaPool,
    pane_publication::{PaneView, PublishedView},
    spawn_pane::publish_grid_change,
    PaneState,
};
use parking_lot::Mutex;
use sonicterm_grid::grid::Cell;
use sonicterm_vt::vt::{CaptureStagingPool, Parser};
use std::sync::Arc;

const PANE_ID: u64 = 37;

/// Use the local producer so viewport reconciliation and capture run without a worker or a PTY.
fn pane() -> PaneState {
    let parser = Parser::new_with_staging_pool(Grid::new(12, 3), None, CaptureStagingPool::new());
    PaneState::new_with_media_pool(Arc::new(Mutex::new(parser)), None, &InlineMediaPool::new())
}

/// Sample the guarded frame path independently of the producer's copy of the viewport anchor.
fn publish(pane: &mut PaneState) -> (Arc<PublishedView<PaneView>>, StatusPaneFacts) {
    let expected = {
        let parser = pane.parser.lock();
        StatusPaneFacts::of(&parser, pane.resolved_viewport(parser.grid()), PANE_ID)
    };
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    let key = pane.display_key();
    pane.request_view(key);
    assert!(pane.service_local_view());
    (pane.take_ready_view(key).expect("complete local publication"), expected)
}

/// A pinned row moves with FIFO eviction. An alternate screen suspends the pin, and a later
/// primary resize and mode change must not bleed into either publication while the parser is busy.
#[test]
fn frozen_status_matches_the_guarded_pin_modes_and_geometry() {
    let mut pane = pane();
    {
        let mut parser = pane.parser.lock();
        parser.resize(17, 4);
        parser.grid_mut().set_scrollback_limit(8);
        parser.grid_mut().scroll_up_counting(8, Cell::default());
        parser.advance(b"\x1b[?1003h");
    }
    pane.pin_viewport_top(Some(4));
    pane.parser.lock().grid_mut().scroll_up(2);
    let (primary, pinned) = publish(&mut pane);
    assert_eq!(primary.payload.grid.view_top_abs(), 2);
    assert_eq!(pinned.scroll_lines, 6);
    assert!(pinned.mouse_captured && !pinned.bracketed_paste && !pinned.alt_screen);
    assert_eq!((pinned.pane_id, pinned.cols, pinned.rows), (PANE_ID, 17, 4));
    assert!(pinned.size_generation > 0);

    pane.parser.lock().advance(b"\x1b[?1049h\x1b[?1003l\x1b[?2004h");
    let (alternate, switched) = publish(&mut pane);
    assert!(switched.alt_screen && switched.bracketed_paste && !switched.mouse_captured);
    assert_eq!(switched.scroll_lines, 0);
    pane.parser.lock().advance(b"\x1b[?1049l\x1b[?2004l");
    pane.pin_viewport_top(Some(0));
    let (oldest, top) = publish(&mut pane);
    assert_eq!(top.scroll_lines, 8, "the oldest retained row is not the live tail");
    pane.pin_viewport_top(None);
    pane.parser.lock().resize(23, 6);
    let (tail, following) = publish(&mut pane);
    assert_eq!(following.scroll_lines, 0);
    assert!(tail.payload.grid.scrollback_len() > 0);
    assert_ne!(following.size_generation, pinned.size_generation);

    let mut live = pane.parser.lock();
    live.resize(31, 7);
    live.advance(b"\x1b[?1003;2004h");
    assert!(pane.parser.try_lock().is_none());
    let mut seen = HashMap::new();
    for (view, expected, resized) in [
        (&primary, pinned, false),
        (&alternate, switched, false),
        (&oldest, top, false),
        (&tail, following, true),
    ] {
        let frozen = StatusPaneFacts::of_view(&view.payload, PANE_ID);
        assert_eq!(frozen, expected, "publication {}", view.serial);
        assert_ne!(frozen, StatusPaneFacts::of(&live, None, PANE_ID));
        assert_eq!(size_changed(&mut seen, frozen), resized);
    }
}

/// Both roles draw a split with the second leaf active and the peer frontmost. Read the guarded
/// oracle before live output diverges. Use the live tail for an output-credit-eligible receipt.
fn status_projection(
    child: bool,
    visible: bool,
    pin: bool,
) -> (App, WindowId, WindowId, crate::app::visible_frame::DisplayFrame, StatusPaneFacts) {
    use crate::app::redraw::redraw_dispatch_tests::{at_ms, paced_owners, set_fake_now, test_base};
    use sonicterm_ui::pane::Rect;

    let base = test_base();
    let (mut app, main, other) = paced_owners(base);
    let (owner, peer) = if child { (other, main) } else { (main, other) };
    app.config.status_line.enabled = visible;
    let _ = app.current_status_line();
    assert_eq!(app.status_line_shown(), visible);
    app.__test_set_frontmost_window(Some(peer));
    let peer_id = app.__test_child_active_pane(peer).unwrap();
    app.observe_status_pane(peer, StatusPaneFacts { pane_id: peer_id, ..Default::default() });
    assert_eq!(app.status_line.pane_facts.contains_key(&peer), visible);
    // The named-window split hook installs a headless right leaf for either role.
    assert!(app.__test_child_split_active_right(owner));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    let active = window.tab_states[window.tabs.active_index()].active_pane;
    let pane = window.panes.get_mut(&active).unwrap();
    let top = {
        let mut parser = pane.parser.lock();
        parser.resize(37, 6);
        parser.grid_mut().scroll_up(4);
        parser.advance(b"\x1b[?1003h\x1b[?2004h");
        parser.grid().scrollback_len() as u64 - 2
    };
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    pane.pin_viewport_top(pin.then_some(top));
    let expected = {
        let parser = pane.parser.lock();
        StatusPaneFacts::of(&parser, pane.resolved_viewport(parser.grid()), active)
    };
    assert_eq!(expected.scroll_lines, if pin { 2 } else { 0 });
    assert_eq!((expected.cols, expected.rows), (37, 6));
    assert!(expected.mouse_captured && expected.bracketed_paste && expected.size_generation > 0);
    let frame =
        crate::app::visible_frame::DisplayFrame::capture(window, Rect::new(0.0, 0.0, 960.0, 480.0))
            .unwrap()
            .unwrap();
    assert_eq!((frame.entries.len(), frame.active_pos), (2, 1));
    assert!(frame.entries.iter().all(|entry| entry.view.payload.overlay.is_none()));
    let entry = &frame.entries[1];
    assert_eq!(entry.id, active);
    assert_eq!(StatusPaneFacts::of_view(&entry.view.payload, active), expected);
    assert!(entry.view.output_generation > window.panes[&active].observed_output_generation);
    set_fake_now(at_ms(base, 100));
    assert!(app.admit_published_redraw(owner, active, entry.view.key()));
    (app, owner, peer, frame, expected)
}

/// A collected frame supplies the strip even on retry, but only a presentation may retire damage.
/// Bound a blocking regression in a child process and keep both visible panes busy through settlement.
#[cfg(any(windows, unix))]
fn check_status_projection(child: bool, presented: bool) {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_render_model::{AckReceipt, AckRows, InlineImage, SnapshotSource};
    use std::sync::atomic::Ordering;

    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, peer, frame, expected) = status_projection(child, true, presented);
    let prior = app.status_line.pane_facts.clone();
    let window = &app.registry.windows[&owner];
    let active = expected.pane_id;
    let observed = window.panes[&active].observed_output_generation;
    let parsers = [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].parser));
    let images =
        [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].inline_images));
    // Lock order: both parsers in layout order before either image store.
    let mut live = parsers.each_ref().map(|parser| parser.lock());
    live[1].resize(49, 8);
    live[1].advance(b"\x1b[?1003l\x1b[?2004l\x1b[?1049h");
    let newer = StatusPaneFacts::of(&live[1], None, active);
    assert!(newer.alt_screen && !newer.mouse_captured && !newer.bracketed_paste);
    assert_eq!(newer.scroll_lines, 0);
    assert_ne!(newer.size_generation, expected.size_generation);
    let totals = Arc::new(DispatchTotals::default());
    let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
    let mut posts = Vec::new();
    let outcome = app
        .present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                let mut media = images.each_ref().map(|store| store.try_lock().unwrap());
                media[1].push(InlineImage {
                    id: active,
                    scroll_mark: 0,
                    row: 0,
                    col: 0,
                    width: 1,
                    height: 1,
                    bgra: Arc::from([0, 0, 0, 255]),
                    kitty: None,
                });
                assert_eq!(app.status_line.pane_facts, prior, "observe after the renderer returns");
                source.lend(|panes| {
                    let focused = &panes[1];
                    assert!(focused.is_active && focused.id == active);
                    assert!(focused.inline_images.is_empty());
                    assert_eq!((focused.grid.cols(), focused.grid.rows()), (37, 6));
                    assert!(focused.live_damage.unwrap().contains(0));
                    // Even a matching receipt returned on retry cannot authorize a clearance.
                    let receipt = AckReceipt::from_read(1, active, focused.grid, AckRows::All);
                    FrameOutcome {
                        outcome: if presented {
                            PresentOutcome::Presented
                        } else {
                            PresentOutcome::AtlasRetry
                        },
                        receipts: vec![receipt],
                    }
                })
            },
            |id, _| {
                posts.push(id);
                true
            },
        )
        .unwrap()
        .expect("current projection");
    drop(scope);
    drop(live);
    assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
    assert_eq!(totals.wait.snapshot().count(), 0);
    assert_eq!(app.status_line.pane_facts.get(&peer), prior.get(&peer));
    let window = app.registry.windows.get_mut(&owner).unwrap();
    if presented {
        assert!(matches!(outcome, PresentOutcome::Presented));
        assert_eq!(posts, [active]);
    } else {
        assert!(matches!(outcome, PresentOutcome::AtlasRetry));
        assert!(posts.is_empty());
        assert_eq!(window.panes[&active].observed_output_generation, observed);
        assert!(!window.panes[&active].publication.has_pending_clearance());
        assert!(frame.project(window).unwrap()[1].ticket.damage.contains(0));
    }
    assert_eq!(app.status_line.pane_facts.get(&owner), Some(&expected));
    assert_eq!(app.status_line.size_seen.get(&active), Some(&expected.size_generation));
}

/// The main window records the pinned second pane, not its first leaf or the foreground child.
#[cfg(any(windows, unix))]
#[test]
fn projected_status_main_observes_the_collected_active_pane() {
    check_status_projection(false, true);
}

/// A child window does not overwrite the main window's last collected facts.
#[cfg(any(windows, unix))]
#[test]
fn projected_status_child_observes_the_collected_active_pane() {
    check_status_projection(true, true);
}

/// A renderer retry still collected the active pane; strip observation grants no output credit.
#[cfg(any(windows, unix))]
#[test]
fn projected_status_retry_observes_without_acknowledging() {
    check_status_projection(true, false);
}

/// Rejected frames cannot publish, nor can a hidden strip or a focus switch during rendering
/// leave facts for a pane that no longer owns the strip.
#[test]
fn projected_status_rejects_stale_foreign_hidden_and_reassigned_facts() {
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};

    for child in [false, true] {
        for case in ["stale", "foreign", "hidden", "focus", "removed"] {
            let (mut app, owner, peer, frame, expected) =
                status_projection(child, case != "hidden", true);
            let target = if case == "foreign" { peer } else { owner };
            if case == "stale" {
                app.registry.windows[&owner].panes[&frame.entries[0].id].display_changed();
            }
            let render = matches!(case, "hidden" | "focus" | "removed");
            assert_eq!(frame.is_current(&app.registry.windows[&target]), render);
            let prior = app.status_line.pane_facts.clone();
            let result = app
                .present_projected(
                    target,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |app, _| {
                        assert!(render, "{case} reached renderer");
                        if case == "focus" {
                            let window = app.registry.windows.get_mut(&owner).unwrap();
                            let change =
                                window.begin_pane_focus_change(frame.entries[0].id).unwrap();
                            window.finish_pointer_pane_focus_change(change);
                            assert!(!frame.is_current(window));
                        } else if case == "removed" {
                            assert!(app.__test_remove_window(owner));
                        }
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                    },
                    |_, _| panic!("no receipt to clear"),
                )
                .unwrap();
            assert_eq!(result.is_some(), render, "{case}");
            assert_eq!(app.status_line.pane_facts, prior, "{case}");
            assert!(!app.status_line.size_seen.contains_key(&expected.pane_id), "{case}");
        }
    }
}

/// Pin a full screen, scroll its first row into history, then change width to detach every
/// pinned row. Both generations count against the byte target; only the history row can go.
fn trim_one_row(parser: &mut Parser) {
    let grid = parser.grid_mut();
    assert_eq!(grid.scrollback_len(), 0);
    let before = grid.budget_trimmed_rows();
    let (cols, rows) = (grid.cols, grid.rows);
    grid.resize(4096, 128);
    grid.row_mut(0)[0].ch = 'x';
    let pinned = grid.freeze_view(None);
    grid.scroll_up(1);
    assert_eq!(grid.scrollback_len(), 1);
    grid.resize(4095, 128);
    assert_eq!(grid.budget_trimmed_rows(), before + 1);
    assert_eq!(grid.scrollback_len(), 0);
    assert_eq!(pinned.row_at_abs(0).unwrap()[0].ch, 'x');
    drop(pinned);
    grid.resize(cols, rows + 1);
}

/// A clear acknowledges past budget loss, not a later trim. A click acknowledges only its own
/// count; neither a newer publication nor a subsequent live clear can revise an older strip.
#[test]
fn frozen_status_keeps_trim_and_clear_counts_for_each_publication() {
    let mut pane = pane();
    trim_one_row(&mut pane.parser.lock());
    let (trimmed, first) = publish(&mut pane);
    pane.parser.lock().grid_mut().clear_scrollback();
    let (cleared, acknowledged) = publish(&mut pane);
    trim_one_row(&mut pane.parser.lock());
    let (again, later) = publish(&mut pane);
    assert_eq!((first.budget_trimmed, first.trim_cleared), (1, 0));
    assert_eq!((acknowledged.budget_trimmed, acknowledged.trim_cleared), (1, 1));
    assert_eq!((later.budget_trimmed, later.trim_cleared), (2, 1));

    let mut live = pane.parser.lock();
    live.grid_mut().clear_scrollback();
    assert_eq!(live.grid().budget_trimmed_at_clear(), 2);
    for (view, expected, pending) in
        [(&trimmed, first, Some(1)), (&cleared, acknowledged, None), (&again, later, Some(1))]
    {
        let frozen = StatusPaneFacts::of_view(&view.payload, PANE_ID);
        assert_eq!(frozen, expected);
        assert_eq!(history_input(frozen, 0), pending);
        assert_eq!(history_input(frozen, frozen.budget_trimmed), None);
    }
}
