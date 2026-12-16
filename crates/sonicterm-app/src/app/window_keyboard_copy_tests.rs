use super::*;
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_grid::grid::{CellFlags, Color};
use winit::keyboard::SmolStr;

/// A main window with one seeded pane whose row 0 reads "abc", in copy mode with "abc" selected.
fn copy_mode_app() -> (App, WindowId, u64, CopyModeState) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let window_id = app.registry.main_window_id.expect("seeded main window");
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    {
        let mut parser = window.panes.get(&pane_id).unwrap().parser.lock();
        let grid = parser.grid_mut();
        grid.goto(0, 0);
        for character in "abc".chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
    let mut state = CopyModeState::new_at((0, 0));
    state.start_select();
    // Copy-mode positions are (column, row): the cursor ends on row 0's third cell.
    state.cursor = (2, 0);
    window.copy_mode = Some(state.clone());
    (app, window_id, pane_id, state)
}

fn yank(app: &mut App, window_id: WindowId) {
    app.handle_window_copy_key(window_id, &Key::Character(SmolStr::new("y")));
}

/// Contract: a copy-mode copy the clipboard refuses returns copy mode with its selection, as a
/// refused selection copy keeps its selection; a copy that succeeds leaves copy mode.
#[test]
fn refused_copy_mode_copy_keeps_copy_mode_and_its_selection() {
    let (mut app, window_id, _, state) = copy_mode_app();
    app.__test_set_memory_clipboard("before");
    app.testing.test_clipboard_write_failure = true;
    yank(&mut app, window_id);
    let restored = app.registry.windows[&window_id].copy_mode.clone();
    assert_eq!(restored, Some(state), "the refused copy returned copy mode and its selection");
    assert_eq!(app.testing.test_clipboard_text.as_deref(), Some("before"), "nothing was written");

    app.testing.test_clipboard_write_failure = false;
    yank(&mut app, window_id);
    assert!(app.registry.windows[&window_id].copy_mode.is_none(), "a written copy exits");
    assert_eq!(app.testing.test_clipboard_text.as_deref(), Some("abc"));
}

/// Contract: a refused copy's state is not returned once the user has started another copy mode
/// or moved to another pane, whose grid its cursor would not name.
#[test]
fn refused_copy_is_not_returned_over_a_newer_owner() {
    let (mut app, window_id, pane_id, state) = copy_mode_app();
    let newer = CopyModeState::new_at((0, 1));
    app.registry.windows.get_mut(&window_id).unwrap().copy_mode = Some(newer.clone());
    app.restore_copy_mode(window_id, pane_id, Some(state.clone()));
    let kept = app.registry.windows[&window_id].copy_mode.clone();
    assert_eq!(kept, Some(newer), "a copy mode started since then is kept");

    app.registry.windows.get_mut(&window_id).unwrap().copy_mode = None;
    app.restore_copy_mode(window_id, pane_id + 1000, Some(state));
    assert!(app.registry.windows[&window_id].copy_mode.is_none(), "another pane gets nothing");
}

/// Keep a different tab busy until every visual operation completes. A blocking lookup causes
/// the holder to time out and the test to fail, rather than deadlocking the test process.
#[test]
fn visual_input_never_waits_for_or_dirties_a_hidden_tab() {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    use sonicterm_ui::{search::SearchState, selection::Selection};
    use std::sync::{atomic::Ordering, mpsc, Arc};
    use std::time::Duration;
    for child in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        app.__test_set_memory_clipboard("unused");
        let owner = if child {
            app.__test_seed_child_window(&["hidden", "visible"])
        } else {
            app.__test_seed_tab("hidden");
            app.__test_seed_tab("visible");
            app.registry.main_window_id.unwrap()
        };
        let kind = app.kind_for(owner);
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.tabs.activate(1);
        let active = window.tab_states[1].active_pane;
        let hidden = window.tab_states[0].active_pane;
        let peer = Arc::clone(&window.panes[&hidden].parser);
        peer.lock().grid_mut().clear_dirty();
        let parser = Arc::clone(&window.panes[&active].parser);
        {
            let mut guard = parser.lock();
            guard.resize(30, 3);
            guard.advance(b"needle\r\nsecond\r\nthird\r\nfourth\r\nfifth");
            guard.grid_mut().clear_dirty();
        }
        let (ready, acquired) = mpsc::channel();
        let (send, release) = mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _guard = peer.lock();
            ready.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(3)).is_ok()
        });
        acquired.recv().unwrap();
        let totals = Arc::new(DispatchTotals::default());
        let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
        app.enter_copy_mode_for_kind(kind);
        let start = app.registry.windows[&owner].copy_mode.as_ref().unwrap().cursor;
        app.handle_window_copy_key(owner, &Key::Named(NamedKey::ArrowLeft));
        let moved = app.registry.windows[&owner].copy_mode.as_ref().unwrap().cursor;
        app.handle_window_copy_key(owner, &Key::Named(NamedKey::Escape));
        app.enter_quick_select_for_kind(kind);
        let quick = app.registry.windows[&owner].copy_mode.as_ref().unwrap().quick_select.is_some();
        app.handle_window_copy_key(owner, &Key::Named(NamedKey::Escape));
        let mut state = CopyModeState::new_at((0, 0));
        state.start_select();
        state.cursor = (2, 0);
        app.registry.windows.get_mut(&owner).unwrap().copy_mode = Some(state.clone());
        app.testing.test_clipboard_write_failure = true;
        yank(&mut app, owner);
        let restored = app.registry.windows[&owner].copy_mode.as_ref() == Some(&state);
        app.testing.test_clipboard_write_failure = false;
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.copy_mode = None;
        window.tab_states[1].search = Some(SearchState::new());
        app.search_handle_ime_commit(owner, "needle");
        app.search_handle_key_parts(
            owner,
            &Key::Named(NamedKey::Enter),
            ModifiersState::empty(),
            None,
            None,
        );
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let jumped = window.panes[&active].viewport_top_abs;
        window.tab_states[1].search = None;
        // Copying an alternate-screen selection consumes its volatile highlight on success.
        {
            let mut guard = parser.lock();
            guard.advance(b"\x1b[?1049h\x1b[Habc");
            let grid = guard.grid_mut();
            grid.clear_dirty();
            let mut selected = Selection::new(0, 0);
            selected.extend(0, 2);
            window.selection = Some(
                selected
                    .with_content_state(
                        active,
                        grid.content_seq(),
                        grid.is_alt(),
                        grid.scrollback_evicted(),
                    )
                    .with_content_fingerprint(grid),
            );
        }
        app.copy_selection_for_kind(kind);
        drop(scope);
        let _ = send.send(());
        let completed = holder.join().unwrap();
        let window = &app.registry.windows[&owner];
        let locks = totals.locks.load(Ordering::Relaxed);
        assert!(completed, "child={child}: waited on hidden parser, {locks} locks");
        assert_ne!(start, moved);
        assert!(restored && quick);
        assert_eq!(jumped, Some(0));
        assert!(window.selection.is_none());
        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("abc"));
        assert_eq!(window.panes[&hidden].parser.lock().grid().dirty_count(), 0);
        assert_eq!(parser.lock().grid().dirty_count(), 0);
        assert!(locks <= 9, "child={child}: {locks} parser locks");
    }
}
