use super::*;

use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_grid::grid::{CellFlags, Color};

fn app_with_main_and_child() -> (App, u64, WindowId, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let main_pane = app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["child"]);
    let child_pane = app.__test_child_active_pane(child).expect("seeded child pane");
    (app, main_pane, child, child_pane)
}

fn install_alt_selection(app: &mut App, window: WindowId, pane_id: u64, row: u64) {
    let selection = {
        let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
        let mut parser = pane.parser.lock();
        let grid = parser.grid_mut();
        grid.enter_alt_screen();
        Selection {
            start: (row, 0),
            end: (row, 3),
            anchored: true,
            pane_id: Some(pane_id),
            content_seq: grid.content_seq(),
            on_alt_screen: grid.is_alt(),
            scrollback_evicted: 0,
            content_fingerprint: None,
        }
        .with_content_fingerprint(grid)
    };
    app.registry.windows.get_mut(&window).unwrap().selection = Some(selection);
}

fn install_primary_selection(app: &mut App, window: WindowId, pane_id: u64, row: u64) {
    let (seq, is_alt, evicted) = {
        let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
        let parser = pane.parser.lock();
        let grid = parser.grid();
        (grid.content_seq(), grid.is_alt(), grid.scrollback_evicted())
    };
    assert!(!is_alt, "primary selection fixture must stay on the primary screen");
    app.registry.windows.get_mut(&window).unwrap().selection = Some(Selection {
        start: (row, 0),
        end: (row, 3),
        anchored: true,
        pane_id: Some(pane_id),
        content_seq: seq,
        on_alt_screen: is_alt,
        scrollback_evicted: evicted,
        content_fingerprint: None,
    });
}

fn write_row(app: &App, window: WindowId, pane_id: u64, row: u16, character: char) {
    let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
    let mut parser = pane.parser.lock();
    let grid = parser.grid_mut();
    grid.goto(row, 0);
    grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
}

fn clear_pane_dirty(app: &App, window: WindowId, pane_id: u64) {
    let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
    pane.parser.lock().grid_mut().clear_dirty();
}

fn pane_dirty_count(app: &App, window: WindowId, pane_id: u64) -> usize {
    let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
    pane.parser.lock().grid().dirty_count()
}

fn run_invalidation(app: &mut App, window: WindowId, pane_id: u64) -> bool {
    let window = app.registry.windows.get_mut(&window).unwrap();
    let pane = window.panes.get(&pane_id).unwrap();
    let parser = pane.parser.lock();
    invalidate_selection_for_content(
        &mut window.selection,
        &mut window.select_anchor,
        pane_id,
        parser.grid(),
    )
}

#[test]
fn ed3_rebases_live_selections_and_rejects_historical_anchors_in_both_windows() {
    // ED3 changes history identity and the resolved viewport, not the surviving selected cells.
    for select_history in [true, false] {
        let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
        let main = app.__test_main_window_id().expect("synthetic main window");
        for (window, pane_id) in [(main, main_pane), (child, child_pane)] {
            {
                let pane =
                    app.registry.windows.get_mut(&window).unwrap().panes.get_mut(&pane_id).unwrap();
                pane.viewport_top_abs = Some(1);
                let mut parser = pane.parser.lock();
                parser.grid_mut().resize(4, 2);
                parser.advance(b"old0\r\nold1\r\nkeep\r\nlive");
                assert_eq!(parser.grid().scrollback_len(), 2);
                assert_eq!(
                    GpuRenderer::resolved_view_top_abs(parser.grid(), pane.viewport_top_abs),
                    1
                );
            }
            let absolute_row = if select_history { 0 } else { 2 };
            install_primary_selection(&mut app, window, pane_id, absolute_row);
            app.registry.windows.get_mut(&window).unwrap().select_anchor = (absolute_row, 1);
            {
                let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
                let mut parser = pane.parser.lock();
                let sequence = parser.grid().content_seq();
                let revision = parser.grid().revision();
                parser.grid_mut().clear_dirty();
                parser.advance(b"\x1b[3J");
                assert_eq!(
                    GpuRenderer::resolved_view_top_abs(parser.grid(), pane.viewport_top_abs),
                    0
                );
                assert_eq!(parser.grid().content_seq(), sequence);
                assert_ne!(parser.grid().revision(), revision);
                assert_eq!(parser.grid().dirty_count(), 2);
            }
            assert_eq!(run_invalidation(&mut app, window, pane_id), select_history);
            let state = app.registry.windows.get(&window).unwrap();
            if select_history {
                assert!(state.selection.is_none());
            } else {
                let selection = state.selection.as_ref().unwrap();
                assert_eq!(selection.start, (0, 0));
                assert_eq!(selection.end, (0, 3));
                assert_eq!(state.select_anchor, (0, 1));
            }
        }
    }
}

#[test]
fn main_and_child_clear_when_selected_alt_content_changes() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (window, pane) in [(main, main_pane), (child, child_pane)] {
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 4, 'x');

        assert!(run_invalidation(&mut app, window, pane));
        assert!(
            app.registry.windows.get(&window).unwrap().selection.is_none(),
            "{window:?} must not leave stale selected text copyable"
        );
    }
}

#[test]
fn main_and_child_preserve_selection_across_same_value_repaints() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (window, pane) in [(main, main_pane), (child, child_pane)] {
        write_row(&app, window, pane, 4, 'x');
        install_alt_selection(&mut app, window, pane, 4);
        let same = {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane).unwrap();
            pane.parser.lock().grid().row(4)[0].clone()
        };
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane).unwrap();
            pane.parser.lock().grid_mut().row_mut(4)[0] = same;
        }

        assert!(!run_invalidation(&mut app, window, pane));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_some());
    }
}

#[test]
fn main_and_child_preserve_selection_when_alt_wheel_changes_no_rows() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (window, pane) in [(main, main_pane), (child, child_pane)] {
        install_alt_selection(&mut app, window, pane, 4);

        // Models a wheel event ignored at a TUI scroll boundary: no grid row
        // changed after the selection baseline, so the selection must survive.
        assert!(!run_invalidation(&mut app, window, pane));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_some());
    }
}

#[test]
fn main_and_child_preserve_selection_for_unrelated_alt_updates() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (window, pane) in [(main, main_pane), (child, child_pane)] {
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 8, 'x');

        assert!(!run_invalidation(&mut app, window, pane));
        assert!(
            app.registry.windows.get(&window).unwrap().selection.is_some(),
            "{window:?} must keep a selection while an unrelated TUI row updates"
        );
    }
}

#[test]
fn valid_alt_copy_clears_main_and_child_selection_after_writing_exact_text() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    // A successful explicit copy is the commit point for an alternate-screen
    // selection: exact text reaches the clipboard before its highlight clears.
    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 4, 's');
        install_alt_selection(&mut app, window, pane, 4);
        clear_pane_dirty(&app, window, pane);
        app.__test_set_memory_clipboard("unchanged");

        // The frame key carries highlight removal. Check the source redraw directly;
        // unchanged terminal rows must not be dirtied to force that frame.
        let asks = crate::app::window_state::window_redraw_requests_for;
        let before = asks(&app.registry.windows[&window]);
        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("s"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_none());
        assert!(asks(&app.registry.windows[&window]) > before, "{window:?} must request repaint");
        assert_eq!(pane_dirty_count(&app, window, pane), 0);
    }
}

#[test]
fn clipboard_failure_preserves_valid_alt_selection_clipboard_and_clean_rows() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");
    app.__test_set_memory_clipboard("original");
    app.__test_set_clipboard_write_failure(true);

    // A rejected clipboard write is not completion: the valid volatile range and
    // existing clipboard survive, and no repaint is scheduled just to clear it.
    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 4, 'f');
        install_alt_selection(&mut app, window, pane, 4);
        clear_pane_dirty(&app, window, pane);

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("original"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_some());
        assert_eq!(pane_dirty_count(&app, window, pane), 0);
    }
}

#[test]
fn stale_alt_copy_clears_before_write_and_preserves_clipboard() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");
    app.__test_set_memory_clipboard("unchanged");

    // Stale alternate-screen rows are rejected before the clipboard boundary,
    // so replacement terminal output can never overwrite the prior clipboard.
    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 4, 'x');

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("unchanged"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_none());
    }
}

#[test]
fn unrelated_alt_update_still_copies_then_clears_selection() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    // Row-level validation ignores unrelated TUI updates, but a later successful
    // explicit copy still consumes the valid alternate-screen selection.
    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 4, 's');
        install_alt_selection(&mut app, window, pane, 4);
        write_row(&app, window, pane, 8, 'x');
        clear_pane_dirty(&app, window, pane);
        app.__test_set_memory_clipboard("unchanged");

        // The frame key carries highlight removal. Check the source redraw directly;
        // unchanged terminal rows must not be dirtied to force that frame.
        let asks = crate::app::window_state::window_redraw_requests_for;
        let before = asks(&app.registry.windows[&window]);
        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("s"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_none());
        assert!(asks(&app.registry.windows[&window]) > before, "{window:?} must request repaint");
        assert_eq!(pane_dirty_count(&app, window, pane), 0);
    }
}

#[test]
fn successful_primary_copy_keeps_main_and_child_selection() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    // Primary-screen selections remain reusable after an explicit successful
    // copy; only alternate-screen volatility changes the completion policy.
    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        write_row(&app, window, pane, 4, 'p');
        install_primary_selection(&mut app, window, pane, 4);
        clear_pane_dirty(&app, window, pane);
        app.__test_set_memory_clipboard("unchanged");

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("p"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_some());
        assert_eq!(pane_dirty_count(&app, window, pane), 0);
    }
}

/// Revalidation rebases the active drag anchor before a later motion rebuilds the range.
#[test]
fn main_and_child_continue_dragging_from_rebased_anchor_after_history_eviction() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (window, pane_id) in [(main, main_pane), (child, child_pane)] {
        let selection = {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut();
            grid.set_scrollback_limit(1);
            grid.goto(0, 0);
            grid.put_char('A', Color::Default, Color::Default, CellFlags::empty());
            grid.goto(1, 0);
            grid.put_char('B', Color::Default, Color::Default, CellFlags::empty());
            grid.scroll_up(1);
            Selection {
                start: (1, 0),
                end: (1, 0),
                anchored: true,
                pane_id: Some(pane_id),
                content_seq: grid.content_seq(),
                on_alt_screen: false,
                scrollback_evicted: grid.scrollback_evicted(),
                content_fingerprint: None,
            }
            .with_content_fingerprint(grid)
        };
        {
            let state = app.registry.windows.get_mut(&window).unwrap();
            state.selection = Some(selection);
            state.select_anchor = (1, 0);
        }
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut();
            grid.goto(1, 0);
            grid.put_char('C', Color::Default, Color::Default, CellFlags::empty());
            grid.scroll_up(1);
        }

        assert!(!run_invalidation(&mut app, window, pane_id));
        let anchor = app.registry.windows.get(&window).unwrap().select_anchor;
        assert_eq!(anchor, (0, 0));
        let continued = app
            .registry
            .windows
            .get(&window)
            .unwrap()
            .cell_drag_selection(anchor, 0, 1)
            .expect("continued drag selection");
        assert_eq!(continued.normalized().0, (0, 0));
    }
}

#[test]
fn main_and_child_rebase_primary_selection_after_history_eviction() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (window, pane_id) in [(main, main_pane), (child, child_pane)] {
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut();
            grid.set_scrollback_limit(1);
            grid.goto(0, 0);
            grid.put_char('A', Color::Default, Color::Default, CellFlags::empty());
            grid.goto(1, 0);
            grid.put_char('B', Color::Default, Color::Default, CellFlags::empty());
            grid.scroll_up(1);
        }
        let (seq, evicted) = {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let parser = pane.parser.lock();
            (parser.grid().content_seq(), parser.grid().scrollback_evicted())
        };
        app.registry.windows.get_mut(&window).unwrap().selection = Some(Selection {
            start: (1, 0),
            end: (1, 0),
            anchored: true,
            pane_id: Some(pane_id),
            content_seq: seq,
            on_alt_screen: false,
            scrollback_evicted: evicted,
            content_fingerprint: None,
        });
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut();
            grid.goto(1, 0);
            grid.put_char('C', Color::Default, Color::Default, CellFlags::empty());
            grid.scroll_up(1);
        }

        assert!(!run_invalidation(&mut app, window, pane_id));
        let selection = app.registry.windows.get(&window).unwrap().selection.unwrap();
        assert_eq!((selection.start.0, selection.end.0), (0, 0));
    }
}

#[test]
fn copy_before_redraw_uses_rebased_primary_text() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (kind, window, pane_id) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut();
            grid.set_scrollback_limit(1);
            grid.goto(0, 0);
            grid.put_char('A', Color::Default, Color::Default, CellFlags::empty());
            grid.goto(1, 0);
            grid.put_char('B', Color::Default, Color::Default, CellFlags::empty());
            grid.scroll_up(1);
        }
        let (seq, evicted) = {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let parser = pane.parser.lock();
            (parser.grid().content_seq(), parser.grid().scrollback_evicted())
        };
        app.registry.windows.get_mut(&window).unwrap().selection = Some(Selection {
            start: (1, 0),
            end: (1, 0),
            anchored: true,
            pane_id: Some(pane_id),
            content_seq: seq,
            on_alt_screen: false,
            scrollback_evicted: evicted,
            content_fingerprint: None,
        });
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let mut parser = pane.parser.lock();
            let grid = parser.grid_mut();
            grid.goto(1, 0);
            grid.put_char('C', Color::Default, Color::Default, CellFlags::empty());
            grid.scroll_up(1);
        }
        app.__test_set_memory_clipboard("unchanged");

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("B"));
    }
}

#[test]
fn copy_before_redraw_rejects_a_selected_primary_row_rewritten_then_scrolled() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");

    for (kind, window, pane_id) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        write_row(&app, window, pane_id, 0, 'A');
        let (seq, evicted) = {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            let parser = pane.parser.lock();
            (parser.grid().content_seq(), parser.grid().scrollback_evicted())
        };
        app.registry.windows.get_mut(&window).unwrap().selection = Some(Selection {
            start: (0, 0),
            end: (0, 0),
            anchored: true,
            pane_id: Some(pane_id),
            content_seq: seq,
            on_alt_screen: false,
            scrollback_evicted: evicted,
            content_fingerprint: None,
        });
        write_row(&app, window, pane_id, 0, 'X');
        {
            let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
            pane.parser.lock().grid_mut().scroll_up(1);
        }
        app.__test_set_memory_clipboard("unchanged");

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("unchanged"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_none());
    }
}

/// Both redraw paths clear stale selection before the typed render entry point borrows it.
#[test]
fn both_redraw_paths_invalidate_before_rendering() {
    for (name, source, selection_arg) in [
        (
            "main",
            concat!(
                include_str!("window_event.rs"),
                "\n",
                include_str!("window_event_pointer.rs"),
                "\n",
                include_str!("window_event_redraw.rs")
            ),
            "&mut main.selection",
        ),
        ("child", include_str!("child_window_redraw.rs"), "&mut child.selection"),
    ] {
        let call = source
            .find("invalidate_selection_for_content(")
            .unwrap_or_else(|| panic!("{name} redraw must call the shared invalidation helper"));
        let render = source[call..]
            .find(".render_releasing(")
            .map(|offset| call + offset)
            .unwrap_or_else(|| panic!("{name} redraw must render after invalidation"));
        assert!(source[call..render].contains(selection_arg));
        assert!(call < render, "{name} must clear stale selection before the renderer borrows it");
    }
}

// ---- copy across automatic wraps ----

/// Feed PTY bytes through the pane's parser, the way the VT worker does.
fn feed(app: &App, window: WindowId, pane_id: u64, bytes: &[u8]) {
    let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
    pane.parser.lock().advance(bytes);
}

/// Install an anchored selection from `start` to `end` bound to the pane's
/// current content identity, as a mouse selection is.
fn install_region_selection(
    app: &mut App,
    window: WindowId,
    pane_id: u64,
    start: (u64, u16),
    end: (u64, u16),
) {
    let selection = {
        let pane = app.registry.windows.get(&window).unwrap().panes.get(&pane_id).unwrap();
        let parser = pane.parser.lock();
        let grid = parser.grid();
        Selection { start, end, anchored: true, ..Selection::new(0, 0) }
            .with_content_state(
                pane_id,
                grid.content_seq(),
                grid.is_alt(),
                grid.scrollback_evicted(),
            )
            .with_content_fingerprint(grid)
    };
    app.registry.windows.get_mut(&window).unwrap().selection = Some(selection);
}

/// Parser output that wraps at the pane width copies as one line in main and
/// child windows, while a real CRLF in the same selection copies as a newline.
#[test]
fn main_and_child_copy_parser_soft_wraps_as_one_line() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");
    let wrapped = "0123456789".repeat(9);

    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        // 90 columns on an 80-column pane: row 1 continues row 0 automatically.
        feed(&app, window, pane, format!("{wrapped}\r\nnext").as_bytes());
        install_region_selection(&mut app, window, pane, (0, 0), (2, 3));
        app.__test_set_memory_clipboard("unchanged");

        app.copy_selection_for_kind(kind);

        let expected = format!("{wrapped}\nnext");
        assert_eq!(app.__test_memory_clipboard().as_deref(), Some(expected.as_str()));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_some());
    }
}

/// A parser line feed that clears an interior wrap mark, without rewriting any
/// cell, invalidates the bound selection before copy, so a stale join never
/// reaches the clipboard.
#[test]
fn parser_line_feed_clearing_an_interior_wrap_mark_invalidates_before_copy() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");
    let wrapped = "0123456789".repeat(9);

    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        feed(&app, window, pane, wrapped.as_bytes());
        install_region_selection(&mut app, window, pane, (0, 0), (1, 9));
        // CUP to the top-left cell, then LF: a hard line into row 1.
        feed(&app, window, pane, b"\x1b[1;1H\n");
        app.__test_set_memory_clipboard("unchanged");

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("unchanged"));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_none());
    }
}

/// A same-value repaint of an interior row and a mark change only on the first
/// selected row leave every interior wrap mark unchanged, so the selection stays
/// valid and still copies the wrapped rows as one line.
#[test]
fn unchanged_interior_wrap_marks_keep_a_wrapped_selection_copyable() {
    let (mut app, main_pane, child, child_pane) = app_with_main_and_child();
    let main = app.__test_main_window_id().expect("synthetic main window");
    let wrapped = "0123456789".repeat(17);

    for (kind, window, pane) in
        [(FrontmostKind::Main, main, main_pane), (FrontmostKind::Child(child), child, child_pane)]
    {
        // 170 columns: rows 1 and 2 both continue their predecessors.
        feed(&app, window, pane, wrapped.as_bytes());
        install_region_selection(&mut app, window, pane, (1, 0), (2, 9));
        // Repaint row 2's second cell with its current value, then LF from row 0
        // into row 1, which clears only the first selected row's incoming mark.
        feed(&app, window, pane, b"\x1b[3;2H1\x1b[1;1H\n");
        app.__test_set_memory_clipboard("unchanged");

        app.copy_selection_for_kind(kind);

        assert_eq!(app.__test_memory_clipboard().as_deref(), Some(&wrapped[80..]));
        assert!(app.registry.windows.get(&window).unwrap().selection.is_some());
    }
}

/// The IME area published from a cursor copied before the render call is today's: the pane origin
/// plus the copied row and column in cells, one cell in size. Reading the held grid gives the same.
#[test]
fn a_copied_cursor_publishes_todays_ime_area() {
    let mut grid = sonicterm_grid::grid::Grid::new(20, 6);
    grid.goto(3, 7);
    let copied = (grid.cursor.row, grid.cursor.col);
    let rect = sonicterm_ui::pane::Rect::new(10.0, 20.0, 200.0, 120.0);
    let publish = |cursor: (u16, u16)| {
        let mut throttle = sonicterm_ui::ime::ImeCursorThrottle::new();
        let mut published = None;
        update_terminal_ime_cursor_area(
            &mut throttle,
            (7, rect),
            cursor,
            (8.0, 16.0),
            (0.0, 0.0),
            |position, size| published = Some((position, size)),
        );
        published
    };
    let expected = Some((
        winit::dpi::PhysicalPosition::new(10 + 7 * 8, 20 + 3 * 16),
        winit::dpi::PhysicalSize::new(8, 16),
    ));
    assert_eq!(publish(copied), expected);
    assert_eq!(publish((grid.cursor.row, grid.cursor.col)), expected);
}

/// The child pointer path asks for one pane's rect; `pane_rect_for` returns exactly what the full
/// `compute_pane_rects_for` layout gives each pane of the child's active tab, after splits, and
/// `None` for a pane that is not there.
#[test]
fn pane_rect_for_matches_the_full_child_layout() {
    let (mut app, _main_pane, child, child_pane) = app_with_main_and_child();
    let outer = sonicterm_ui::pane::Rect::new(0.0, 24.0, 900.0, 600.0);
    let window = app.registry.windows.get_mut(&child).unwrap();
    window.test_pane_viewport = Some((outer, 10.0, 20.0));
    let tree = &mut window.tab_states[window.tabs.active_index()].tree;
    tree.split(child_pane, sonicterm_types::Direction::Right, 9_001);
    tree.split(9_001, sonicterm_types::Direction::Down, 9_002);
    let window = &app.registry.windows[&child];
    let layout = App::compute_pane_rects_for(window);
    assert_eq!(layout.len(), 3);
    for (pane_id, rect) in layout {
        assert_eq!(App::pane_rect_for(window, pane_id), Some(rect), "pane {pane_id}");
    }
    assert_eq!(App::pane_rect_for(window, 123_456), None);
}

/// A resize records its parser hold once per pane only while the counters are on: a pane with
/// counters gets one `resize_hold` sample per resize, and a pane without them records nothing.
#[test]
fn a_resize_records_its_parser_hold_only_with_counters() {
    let stats = std::sync::Arc::new(crate::app::frame_counters::VtFrameStats::default());
    let pool = crate::app::media::InlineMediaPool::new();
    let pane_with = |counted: bool| {
        let parser = std::sync::Arc::new(parking_lot::Mutex::new(sonicterm_vt::vt::Parser::new(
            sonicterm_grid::grid::Grid::new(10, 4),
        )));
        let mut pane = PaneState::new_with_media_pool(parser, None, &pool);
        pane.frame_counters = counted.then(|| {
            crate::app::frame_counters::PaneFrameCounters::new(std::sync::Arc::clone(&stats))
        });
        pane
    };
    let panes: HashMap<u64, PaneState> = [(1, pane_with(true)), (2, pane_with(false))].into();
    let rect = sonicterm_ui::pane::Rect::new(0.0, 0.0, 200.0, 100.0);
    for width_px in [200.0, 160.0] {
        let rects = [(1, sonicterm_ui::pane::Rect { w: width_px, ..rect }), (2, rect)];
        resize_panes_to_rects(&panes, &rects, 10.0, 20.0, [0.0; 4]);
    }
    // Two resizes of the counted pane; the uncounted pane shares the stats and adds nothing.
    assert_eq!(stats.resize_hold.snapshot().count(), 2);
    assert_eq!(panes[&1].parser.lock().grid().cols, 16);
}
