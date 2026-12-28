use super::*;

#[cfg(any(windows, unix))]
use crate::app::{
    mod_tests::{attach_idle_pty, input_test_windows, InputTestApp, PtySubmissions},
    pty_test_support::isolated,
};
#[cfg(any(windows, unix))]
use sonicterm_cfg::keymap::BroadcastScope;
#[cfg(any(windows, unix))]
use sonicterm_ui::{broadcast::BroadcastState, copy_mode::CopyModeState, search::SearchState};

/// Menu actions belong to the visible name editor before an underlying search or READONLY gate.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_menu_paste_precedes_search_and_readonly() {
    if isolated() {
        return;
    }
    assert_window_name_paste_matrix(true);
}

/// Explicit actions keep the name editor's source window even when cached focus names its sibling.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_explicit_paste_precedes_search_and_readonly() {
    if isolated() {
        return;
    }
    assert_window_name_paste_matrix(false);
}

/// Both dispatch paths preserve Unicode caret insertion without writing to a terminal or search.
#[cfg(any(windows, unix))]
fn assert_window_name_paste_matrix(menu: bool) {
    use sonicterm_ui::{command_palette::CommandPaletteMode, text_edit::TextEdit};
    for owner_index in 0..2 {
        let (mut app, windows, submitted) = window_name_paste_fixture(owner_index);
        let (owner, _) = windows[owner_index];
        let (other, _) = windows[(owner_index + 1) % windows.len()];
        // Headless Some(main) is classified Child; None exercises the real menu main fallback.
        let focuses = if !menu {
            vec![Some(other)]
        } else if owner_index == 0 {
            vec![None, Some(owner)]
        } else {
            vec![Some(owner)]
        };
        assert_eq!(app.kind_for(owner) == FrontmostKind::Main, owner_index == 0);
        for focus in focuses {
            for (read_only, search_open) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                configure_window_name_underlay(&mut app, &windows, owner, read_only, search_open);
                app.registry.windows.get_mut(&owner).unwrap().custom_window_name = "你é好".into();
                app.start_rename_window(owner);
                assert_eq!(
                    app.interaction.palette_attached_window,
                    (owner_index != 0).then_some(owner)
                );
                assert_eq!(app.interaction.window_rename_target, app.window_key(owner));
                app.interaction.command_palette.apply_text_edit(TextEdit::MoveStart);
                app.interaction.command_palette.apply_text_edit(TextEdit::MoveForward);
                app.registry.frontmost_window = focus;
                app.__test_set_memory_clipboard("界");
                let searches = window_name_search_snapshot(&app, &windows);
                let modes: Vec<_> = windows
                    .iter()
                    .map(|(id, _)| app.registry.windows[id].copy_mode.clone())
                    .collect();
                app.wait_for_input_queues();
                // Settle only the overlay owner's prior request before dispatching fresh input.
                let previous =
                    app.registry.windows.get_mut(&owner).unwrap().capture_redraw_snapshot();
                app.finish_window_redraw(
                    owner,
                    &previous,
                    crate::app::redraw::FrameSettlement::Settled,
                    Instant::now(),
                );
                dispatch_window_name_test_paste(&mut app, owner, menu);
                let captures = (app.__test_drain_pty_writes(), submitted.take());
                assert_eq!(
                    app.interaction.command_palette.query(),
                    "你界é好",
                    "menu={menu} owner={owner_index} read_only={read_only} search={search_open}"
                );
                assert!(
                    app.registry.windows[&owner].redraw.input_pending(),
                    "accepted name input must invalidate its overlay"
                );
                assert_eq!(app.interaction.command_palette.cursor(), "你界".len());
                assert_eq!(
                    app.interaction.command_palette.mode(),
                    CommandPaletteMode::RenameWindow
                );
                assert_eq!(app.interaction.window_rename_target, app.window_key(owner));
                assert_eq!(window_name_search_snapshot(&app, &windows), searches);
                assert_eq!(captures, (Vec::new(), Vec::new()), "rename paste reached a PTY");
                for ((id, _), mode) in windows.iter().zip(&modes) {
                    assert_eq!(&app.registry.windows[id].copy_mode, mode);
                    assert!(app.registry.windows[id].notification.is_none());
                }
                assert_eq!(app.registry.windows[&owner].custom_window_name, "你é好");
                assert_eq!(app.registry.frontmost_window, focus);
                // Submission uses the captured WindowKey, not the newer focus used for this Enter.
                app.registry.frontmost_window = Some(other);
                assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter)));
                assert_eq!(app.registry.windows[&owner].custom_window_name, "你界é好");
                assert_eq!(app.registry.windows[&other].custom_window_name, "");
                assert!(!app.interaction.command_palette.is_open());
                assert_eq!(app.interaction.window_rename_target, None);
            }
        }
    }
}

/// Rejected chunks and absent clipboard data stay consumed, retaining atomic validation feedback.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_paste_rejects_chunks_without_fallback() {
    use sonicterm_ui::command_palette::WindowNameError;
    if isolated() {
        return;
    }
    for owner_index in 0..2 {
        let (mut app, windows, submitted) = window_name_paste_fixture(owner_index);
        let (owner, _) = windows[owner_index];
        let (other, _) = windows[(owner_index + 1) % windows.len()];
        for menu in [true, false] {
            for read_only in [false, true] {
                for search_open in [false, true] {
                    configure_window_name_underlay(
                        &mut app,
                        &windows,
                        owner,
                        read_only,
                        search_open,
                    );
                    app.registry.windows.get_mut(&owner).unwrap().custom_window_name =
                        "Keep".into();
                    app.start_rename_window(owner);
                    app.registry.frontmost_window = Some(if menu { owner } else { other });
                    let searches = window_name_search_snapshot(&app, &windows);
                    let payloads = [
                        (Some("bad\nchunk".into()), WindowNameError::ControlCharacter),
                        (Some("bad\u{7f}chunk".into()), WindowNameError::ControlCharacter),
                        (Some("bad\u{2028}chunk".into()), WindowNameError::ControlCharacter),
                        (Some("bad\u{2029}chunk".into()), WindowNameError::ControlCharacter),
                        (Some("界".repeat(129)), WindowNameError::TooLong),
                        (Some(String::new()), WindowNameError::ControlCharacter),
                        (None, WindowNameError::ControlCharacter),
                    ];
                    for (text, error) in payloads {
                        app.interaction.command_palette.set_query("Keep");
                        if text.as_ref().is_none_or(String::is_empty) {
                            // Empty or unavailable input must not erase an earlier rejection.
                            app.interaction.command_palette.input_window_name("\n");
                        }
                        app.testing.test_clipboard_text = text;
                        app.clipboard = None;
                        app.wait_for_input_queues();
                        dispatch_window_name_test_paste(&mut app, owner, menu);
                        let captures = (app.__test_drain_pty_writes(), submitted.take());
                        assert_eq!(app.interaction.command_palette.query(), "Keep");
                        assert_eq!(
                            app.interaction.command_palette.window_name_error(),
                            Some(error),
                            "menu={menu} owner={owner_index} ro={read_only} search={search_open}"
                        );
                        assert_eq!(window_name_search_snapshot(&app, &windows), searches);
                        assert_eq!(captures, (Vec::new(), Vec::new()), "rejected paste leaked");
                        assert_eq!(app.registry.windows[&owner].custom_window_name, "Keep");
                        assert!(app.interaction.command_palette.is_open());
                    }
                    // Escape discards the rejected edit rather than saving a partial name.
                    assert!(app.command_palette_handle_logical_key(&Key::Named(NamedKey::Escape)));
                    assert!(!app.interaction.command_palette.is_open());
                    assert_eq!(app.registry.windows[&owner].custom_window_name, "Keep");
                }
            }
        }
    }
}

/// A composing name editor consumes action paste exactly as it consumes the keyboard paste chord.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_paste_during_composition_is_consumed() {
    if isolated() {
        return;
    }
    for owner_index in 0..2 {
        let (mut app, windows, submitted) = window_name_paste_fixture(owner_index);
        let (owner, _) = windows[owner_index];
        let (other, _) = windows[(owner_index + 1) % windows.len()];
        for menu in [true, false] {
            for (read_only, search_open) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                configure_window_name_underlay(&mut app, &windows, owner, read_only, search_open);
                app.registry.windows.get_mut(&owner).unwrap().custom_window_name = "Keep".into();
                app.start_rename_window(owner);
                app.registry.windows.get_mut(&owner).unwrap().ime.handle_preedit("compose", None);
                app.registry.frontmost_window = Some(if menu { owner } else { other });
                app.__test_set_memory_clipboard("must stay local");
                let searches = window_name_search_snapshot(&app, &windows);
                app.wait_for_input_queues();
                dispatch_window_name_test_paste(&mut app, owner, menu);
                let captures = (app.__test_drain_pty_writes(), submitted.take());
                assert_eq!(app.interaction.command_palette.query(), "Keep");
                assert_eq!(app.interaction.command_palette.window_name_error(), None);
                assert!(app.registry.windows[&owner].ime.is_composing());
                assert_eq!(window_name_search_snapshot(&app, &windows), searches);
                assert_eq!(captures, (Vec::new(), Vec::new()), "composing paste leaked");
                app.registry.windows.get_mut(&owner).unwrap().ime.cancel();
                app.cancel_window_rename(owner);
            }
        }
    }
}

/// An open editor in another window cannot steal menu or explicit-source search paste.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_paste_respects_another_live_source() {
    if isolated() {
        return;
    }
    for owner_index in 0..2 {
        let (mut app, windows, submitted) = window_name_paste_fixture(owner_index);
        let (owner, _) = windows[owner_index];
        let (other, _) = windows[(owner_index + 1) % windows.len()];
        for menu in [true, false] {
            configure_window_name_underlay(&mut app, &windows, owner, false, true);
            app.registry.windows.get_mut(&owner).unwrap().custom_window_name = "Keep".into();
            app.start_rename_window(owner);
            app.__test_set_memory_clipboard(" search");
            // Menu resolves focus at drain time; explicit actions must ignore the cached owner.
            let focus = Some(if menu { other } else { owner });
            app.registry.frontmost_window = focus;
            app.wait_for_input_queues();
            dispatch_window_name_test_paste(&mut app, other, menu);
            let captures = (app.__test_drain_pty_writes(), submitted.take());
            assert_eq!(app.interaction.command_palette.query(), "Keep");
            assert_eq!(app.interaction.window_rename_target, app.window_key(owner));
            assert_eq!(
                app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
                "underlay"
            );
            assert_eq!(
                app.registry.windows[&other].tab_states[0].search.as_ref().unwrap().query,
                "peer search"
            );
            assert_eq!(captures, (Vec::new(), Vec::new()));
            assert_eq!(app.registry.frontmost_window, focus);
            app.cancel_window_rename(owner);
        }
    }
}

/// Closing or hiding the owner cancels its editor without hijacking paste in a surviving window.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_paste_after_owner_close_or_hide_keeps_live_routing() {
    if isolated() {
        return;
    }
    for owner_index in 0..2 {
        let (mut app, windows, submitted) = window_name_paste_fixture(owner_index);
        let (owner, _) = windows[owner_index];
        let (other, _) = windows[(owner_index + 1) % windows.len()];
        configure_window_name_underlay(&mut app, &windows, owner, false, true);
        app.registry.windows.get_mut(&owner).unwrap().custom_window_name = "Keep".into();
        app.start_rename_window(owner);
        app.__test_set_memory_clipboard("live");
        if owner_index == 0 {
            app.hide_main_window();
            assert!(app.registry.windows[&owner].hidden);
        } else {
            app.release_child_window_registries(owner);
            let removed = app.registry.remove_window(owner).unwrap();
            let handled = app.run_action_for_window(&Action::PasteFromClipboard, owner);
            let captures = (app.__test_drain_pty_writes(), submitted.take());
            // Return PTY custody before any assertion so InputTestApp also cleans a failing test.
            app.registry.insert_window(owner, removed);
            assert!(!handled, "a closed explicit source must not fall back to main");
            assert_eq!(captures, (Vec::new(), Vec::new()));
        }
        assert!(!app.interaction.command_palette.is_open());
        assert_eq!(app.interaction.window_rename_target, None);
        app.registry.frontmost_window = Some(other);
        app.wait_for_input_queues();
        dispatch_window_name_test_paste(&mut app, other, true);
        assert_eq!(
            app.registry.windows[&other].tab_states[0].search.as_ref().unwrap().query,
            "peerlive"
        );
        assert_eq!(
            app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
            "underlay"
        );
        assert_eq!(app.registry.windows[&owner].custom_window_name, "Keep");
        assert_eq!((app.__test_drain_pty_writes(), submitted.take()), (Vec::new(), Vec::new()));
        assert!(!app.interaction.command_palette.is_open());
    }
}

/// Without a name editor, both entrypoints retain search ownership and ordinary terminal admission.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_window_name_paste_without_modal_preserves_normal_routes() {
    if isolated() {
        return;
    }
    for owner_index in 0..2 {
        let (mut app, windows, submitted) = window_name_paste_fixture(owner_index);
        let (owner, _) = windows[owner_index];
        let (other, _) = windows[(owner_index + 1) % windows.len()];
        for menu in [true, false] {
            for (read_only, search_open) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                configure_window_name_underlay(&mut app, &windows, owner, read_only, search_open);
                app.registry.frontmost_window = Some(if menu { owner } else { other });
                app.__test_set_memory_clipboard("plain");
                app.wait_for_input_queues();
                dispatch_window_name_test_paste(&mut app, owner, menu);
                let captures = (app.__test_drain_pty_writes(), submitted.take());
                if search_open {
                    assert_eq!(
                        app.registry.windows[&owner].tab_states[0].search.as_ref().unwrap().query,
                        "underlayplain"
                    );
                } else {
                    assert!(app.registry.windows[&owner].tab_states[0].search.is_none());
                }
                if read_only || search_open {
                    assert_eq!(captures, (Vec::new(), Vec::new()));
                } else {
                    let expected = window_name_terminal_writes(&windows, owner_index, "plain");
                    assert_eq!(captures, (expected.clone(), expected));
                }
                assert!(!app.interaction.command_palette.is_open());
                assert_eq!(
                    app.registry.windows[&other].tab_states[0].search.as_ref().unwrap().query,
                    "peer"
                );
            }
        }
    }
}

/// Real PTYs plus a successful broadcast control prevent vacuous no-delivery assertions.
#[cfg(any(windows, unix))]
fn window_name_paste_fixture(
    owner_index: usize,
) -> (InputTestApp, [(WindowId, u64); 3], PtySubmissions) {
    let (mut app, windows) = input_test_windows();
    let (owner, source) = windows[owner_index];
    let (_, bracketed) = windows[(owner_index + 1) % windows.len()];
    app.pane_by_id(bracketed).unwrap().parser.lock().advance(b"\x1b[?2004h");
    app.interaction.broadcast =
        BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
    app.__test_enable_pty_write_log();
    app.clipboard = None;
    app.__test_set_memory_clipboard("probe");
    let submitted = PtySubmissions::start();
    app.wait_for_input_queues();
    assert!(app.run_action_for_window(&Action::PasteFromClipboard, owner));
    let expected = window_name_terminal_writes(&windows, owner_index, "probe");
    assert_eq!(app.__test_drain_pty_writes(), expected);
    assert_eq!(submitted.take(), expected);
    app.wait_for_input_queues();
    (app, windows, submitted)
}

/// A hidden main window's search consumes explicit copy and paste without touching its query, selection, clipboard, or any PTY.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_hidden_search_consumes_explicit_clipboard_without_effect() {
    if isolated() {
        return;
    }
    // The fixture's delivered broadcast paste proves the empty captures below are not vacuous.
    let (mut app, windows, submitted) = window_name_paste_fixture(0);
    let (main, _) = windows[0];
    set_search_paste_query(&mut app, main, "needle");
    {
        let window = app.registry.windows.get_mut(&main).unwrap();
        let search = window.tab_states[window.tabs.active_index()].search.as_mut().unwrap();
        // Keep the anchor at zero so an unguarded copy would have field text to leak.
        search.set_cursor(0);
        search.extend_to(4);
        assert_eq!(search.selected_text(), Some("need"));
    }
    app.__test_set_memory_clipboard("sentinel");
    app.hide_main_window();
    assert!(app.registry.windows[&main].hidden);
    let snapshot = |app: &App| {
        let window = &app.registry.windows[&main];
        window.tab_states[window.tabs.active_index()]
            .search
            .as_ref()
            .map(|search| (search.query.clone(), search.cursor(), search.selected_range()))
    };
    let before = snapshot(&app);
    app.wait_for_input_queues();
    for (copy, action) in [(true, Action::CopyToClipboard), (false, Action::PasteFromClipboard)] {
        assert!(app.run_action_for_window(&action, main), "copy={copy}");
        assert_eq!(snapshot(&app), before, "copy={copy}");
        assert_eq!(app.__test_memory_clipboard().as_deref(), Some("sentinel"), "copy={copy}");
        assert_eq!(
            (app.__test_drain_pty_writes(), submitted.take()),
            (Vec::new(), Vec::new()),
            "copy={copy}"
        );
    }
}

/// Match destination order and prove that the bracketed receiver retains its own negotiated mode.
#[cfg(any(windows, unix))]
fn window_name_terminal_writes(
    windows: &[(WindowId, u64); 3],
    owner_index: usize,
    text: &str,
) -> Vec<(u64, Vec<u8>)> {
    let source = windows[owner_index].1;
    let bracketed = windows[(owner_index + 1) % windows.len()].1;
    let peers: std::collections::BTreeSet<_> =
        windows.iter().map(|(_, pane)| *pane).filter(|pane| *pane != source).collect();
    std::iter::once(source)
        .chain(peers)
        .map(|pane| {
            let bytes = if pane == bracketed {
                format!("\x1b[200~{text}\x1b[201~").into_bytes()
            } else {
                text.as_bytes().to_vec()
            };
            (pane, bytes)
        })
        .collect()
}

/// Seed distinct searches so a modal leak into either its underlay or another window is observable.
#[cfg(any(windows, unix))]
fn configure_window_name_underlay(
    app: &mut App,
    windows: &[(WindowId, u64); 3],
    owner: WindowId,
    read_only: bool,
    search_open: bool,
) {
    for (id, _) in windows {
        set_search_paste_query(app, *id, if *id == owner { "underlay" } else { "peer" });
        app.registry.windows.get_mut(id).unwrap().copy_mode = None;
    }
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.copy_mode = read_only.then(|| CopyModeState::read_only_at((0, 0)));
    if !search_open {
        window.tab_states[0].search = None;
    }
}

/// Route through the public action seam or the real bridge drain, never the private paste helper.
#[cfg(any(windows, unix))]
fn dispatch_window_name_test_paste(app: &mut App, owner: WindowId, menu: bool) {
    if menu {
        assert!(crate::menubar_bridge::drain().is_empty());
        // Without a native proxy, push_action still queues the action before returning false.
        let _ = crate::menubar_bridge::push_action(Action::PasteFromClipboard);
        app.__test_drain_menubar_actions();
        assert!(crate::menubar_bridge::drain().is_empty());
    } else {
        assert!(app.run_action_for_window(&Action::PasteFromClipboard, owner));
    }
}

/// Keep each search's text and caret in the identity check without relying on renderer state.
#[cfg(any(windows, unix))]
fn window_name_search_snapshot(
    app: &App,
    windows: &[(WindowId, u64); 3],
) -> Vec<Option<(String, usize)>> {
    windows
        .iter()
        .map(|(id, _)| {
            let window = &app.registry.windows[id];
            window.tab_states[window.tabs.active_index()]
                .search
                .as_ref()
                .map(|search| (search.query.clone(), search.cursor()))
        })
        .collect()
}

/// Search owns explicit-source clipboard paste before READONLY, without changing another tab, window, or PTY.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_search_paste_explicit_source_matrix() {
    if isolated() {
        return;
    }
    for source_index in 0..3 {
        let (mut app, windows) = search_paste_fixture();
        let (source_window, source) = windows[source_index];
        let (other_window, bracketed) = windows[(source_index + 1) % 3];
        let (_, peer) = windows[(source_index + 2) % 3];
        let inactive = next_pane_id();
        let parser = Arc::new(Mutex::new(Parser::new(Grid::new(40, 3))));
        let mut inactive_tab = TabState::new(PaneTree::leaf(inactive), inactive);
        let mut inactive_search = SearchState::new();
        inactive_search.set_query("inactive", parser.lock().grid());
        inactive_tab.search = Some(inactive_search);
        let window = app.registry.windows.get_mut(&source_window).unwrap();
        window.panes.insert_for_test(inactive, PaneState::new(parser, None));
        window.tabs.insert(0, Tab::new("inactive"));
        window.tab_states.insert(0, inactive_tab);
        window.tabs.activate(1);
        attach_idle_pty(&mut app, source_window, inactive);
        app.pane_by_id(bracketed).unwrap().parser.lock().advance(b"\x1b[?2004h");
        app.interaction.broadcast =
            BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
        app.registry.frontmost_window = Some(other_window);
        app.__test_set_memory_clipboard("le");
        let submitted = PtySubmissions::start();

        // Writable search, silent READONLY refusal, and guarded terminal delivery are baseline controls.
        for (read_only, search_open) in [(false, true), (true, false), (false, false), (true, true)]
        {
            set_search_paste_query(&mut app, source_window, "need");
            let window = app.registry.windows.get_mut(&source_window).unwrap();
            window.copy_mode = read_only.then(|| CopyModeState::read_only_at((0, 0)));
            if !search_open {
                window.tab_states[1].search = None;
            }
            let modes: Vec<_> =
                windows.iter().map(|(id, _)| app.registry.windows[id].copy_mode.clone()).collect();
            app.wait_for_input_queues();
            assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
            let attempts = app.__test_drain_pty_writes();
            let accepted = submitted.take();
            if search_open {
                let search =
                    app.registry.windows[&source_window].tab_states[1].search.as_ref().unwrap();
                assert_eq!(search.query, "needle", "source={source_index} read_only={read_only}");
                assert_eq!(search.cursor(), "needle".len());
                assert_eq!(search.matches.len(), 7);
                assert_eq!(search.current, Some(1));
                assert_eq!(search.requested_scroll_row, None);
            } else {
                assert!(app.registry.windows[&source_window].tab_states[1].search.is_none());
            }
            if read_only || search_open {
                assert_eq!((attempts, accepted), (Vec::new(), Vec::new()));
            } else {
                let expected: Vec<_> = std::iter::once(source)
                    .chain(std::collections::BTreeSet::from([bracketed, peer, inactive]))
                    .map(|pane| {
                        let bytes = if pane == bracketed {
                            b"\x1b[200~le\x1b[201~".to_vec()
                        } else {
                            b"le".to_vec()
                        };
                        (pane, bytes)
                    })
                    .collect();
                assert_eq!(attempts, expected);
                assert_eq!(accepted, expected);
            }
            assert_eq!(
                app.registry.windows[&source_window].tab_states[0].search.as_ref().unwrap().query,
                "inactive"
            );
            for ((id, pane), mode) in windows.iter().zip(&modes) {
                let window = &app.registry.windows[id];
                assert_eq!(&window.copy_mode, mode);
                assert_eq!(window.panes[pane].viewport_top_abs, Some(3));
                assert!(window.notification.is_none());
                if *id != source_window {
                    let search =
                        window.tab_states[window.tabs.active_index()].search.as_ref().unwrap();
                    assert_eq!(search.query, "other");
                    assert_eq!(search.cursor(), "other".len());
                    assert_eq!(search.current, None);
                }
            }
            assert_eq!(app.registry.frontmost_window, Some(other_window));
        }
    }
}

/// A writable search with a missing active pane consumes paste instead of leaking it to its still-armed AllTabs peers.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_search_paste_missing_pane_never_broadcasts() {
    if isolated() {
        return;
    }
    for source_index in 0..3 {
        let (mut app, windows) = search_paste_fixture();
        let (source_window, source) = windows[source_index];
        let (other_window, _) = windows[(source_index + 1) % 3];
        app.interaction.broadcast =
            BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
        app.registry.frontmost_window = Some(other_window);
        app.__test_set_memory_clipboard("probe");
        let submitted = PtySubmissions::start();
        // Prove that the same source and live peers admit terminal paste before removing only the source pane.
        app.registry.windows.get_mut(&source_window).unwrap().tab_states[0].search = None;
        app.wait_for_input_queues();
        assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
        let peers: std::collections::BTreeSet<_> =
            windows.iter().map(|(_, pane)| *pane).filter(|pane| *pane != source).collect();
        let expected: Vec<_> =
            std::iter::once(source).chain(peers).map(|pane| (pane, b"probe".to_vec())).collect();
        assert_eq!(app.__test_drain_pty_writes(), expected);
        assert_eq!(submitted.take(), expected);
        set_search_paste_query(&mut app, source_window, "keep");
        app.wait_for_input_queues();
        let removed = app
            .registry
            .windows
            .get_mut(&source_window)
            .unwrap()
            .panes
            .remove_for_test(&source)
            .unwrap();
        assert_eq!(app.registry.windows[&source_window].tab_states[0].active_pane, source);
        assert_eq!(app.__test_broadcast_source(), Some(source));
        assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
        let attempts = app.__test_drain_pty_writes();
        let accepted = submitted.take();
        // Restore custody before assertions so InputTestApp owns teardown even when the regression fails.
        app.registry
            .windows
            .get_mut(&source_window)
            .unwrap()
            .panes
            .insert_for_test(source, removed);
        for (id, pane) in windows {
            assert_eq!(
                app.registry.windows[&id].tab_states[0].search.as_ref().unwrap().query,
                if id == source_window { "keep" } else { "other" }
            );
            assert_eq!(app.registry.windows[&id].panes[&pane].viewport_top_abs, Some(3));
            assert!(app.registry.windows[&id].copy_mode.is_none());
            assert!(app.registry.windows[&id].notification.is_none());
        }
        assert_eq!(
            (attempts, accepted),
            (Vec::new(), Vec::new()),
            "source={source_index}: an open search owns the paste even without its active pane"
        );
        assert_eq!(app.registry.frontmost_window, Some(other_window));
    }
}

/// READONLY search retains Unicode caret semantics and consumes empty, unavailable, stale-window, and missing-pane pastes locally.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_search_paste_unicode_and_unavailable_targets() {
    use sonicterm_ui::text_edit::TextEdit;
    if isolated() {
        return;
    }
    for source_index in 0..3 {
        let (mut app, windows) = search_paste_fixture();
        let (source_window, source) = windows[source_index];
        let (other_window, _) = windows[(source_index + 1) % 3];
        app.interaction.broadcast =
            BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
        app.registry.frontmost_window = Some(other_window);
        let submitted = PtySubmissions::start();
        // Successful delivery to these same peers proves that empty captures below are not disconnected-PTY artifacts.
        app.registry.windows.get_mut(&source_window).unwrap().tab_states[0].search = None;
        app.__test_set_memory_clipboard("probe");
        app.wait_for_input_queues();
        assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
        let peers: std::collections::BTreeSet<_> =
            windows.iter().map(|(_, pane)| *pane).filter(|pane| *pane != source).collect();
        let expected: Vec<_> =
            std::iter::once(source).chain(peers).map(|pane| (pane, b"probe".to_vec())).collect();
        assert_eq!(app.__test_drain_pty_writes(), expected);
        assert_eq!(submitted.take(), expected);
        app.wait_for_input_queues();
        app.registry.windows.get_mut(&source_window).unwrap().copy_mode =
            Some(CopyModeState::read_only_at((0, 0)));
        set_search_paste_query(&mut app, source_window, "你🙂好");
        let window = app.registry.windows.get_mut(&source_window).unwrap();
        let parser = window.panes[&source].parser.lock();
        let search = window.tab_states[0].search.as_mut().unwrap();
        search.apply_text_edit(TextEdit::MoveStart, parser.grid());
        search.apply_text_edit(TextEdit::MoveForward, parser.grid());
        drop(parser);
        app.__test_set_memory_clipboard("é\r\n\x1b\x7f");
        assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
        let search = app.registry.windows[&source_window].tab_states[0].search.as_ref().unwrap();
        assert_eq!(
            search.query, "你é🙂好",
            "source={source_index}: READONLY search accepts clipboard text at its caret"
        );
        assert_eq!(search.cursor(), "你é".len());
        assert_eq!(search.matches.len(), 7);
        assert_eq!(search.current, Some(1));
        assert_eq!(search.requested_scroll_row, None);
        assert_eq!((app.__test_drain_pty_writes(), submitted.take()), (Vec::new(), Vec::new()));

        for text in [Some(""), Some("\r\n\t\x1b\x7f"), None] {
            // None removes both sources of clipboard data rather than falling back to the user's native clipboard.
            app.testing.test_clipboard_text = text.map(str::to_owned);
            app.clipboard = None;
            assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
            let search =
                app.registry.windows[&source_window].tab_states[0].search.as_ref().unwrap();
            assert_eq!(search.query, "你é🙂好");
            assert_eq!(search.cursor(), "你é".len());
            assert_eq!(search.matches.len(), 7);
            assert_eq!(search.current, Some(1));
            assert_eq!(search.requested_scroll_row, None);
            assert_eq!((app.__test_drain_pty_writes(), submitted.take()), (Vec::new(), Vec::new()));
        }
        app.__test_set_memory_clipboard("discard");
        for read_only in [true, false] {
            app.registry.windows.get_mut(&source_window).unwrap().copy_mode =
                read_only.then(|| CopyModeState::read_only_at((0, 0)));
            let removed = app
                .registry
                .windows
                .get_mut(&source_window)
                .unwrap()
                .panes
                .remove_for_test(&source)
                .unwrap();
            // Leave both active_pane and the armed AllTabs source stale; no live-source broadcast check may hide a leak.
            assert_eq!(app.registry.windows[&source_window].tab_states[0].active_pane, source);
            assert_eq!(app.__test_broadcast_source(), Some(source));
            assert!(app.run_action_for_window(&Action::PasteFromClipboard, source_window));
            let captures = (app.__test_drain_pty_writes(), submitted.take());
            app.registry
                .windows
                .get_mut(&source_window)
                .unwrap()
                .panes
                .insert_for_test(source, removed);
            assert_eq!(
                captures,
                (Vec::new(), Vec::new()),
                "source={source_index} missing-pane read_only={read_only}"
            );
            let search =
                app.registry.windows[&source_window].tab_states[0].search.as_ref().unwrap();
            assert_eq!(search.query, "你é🙂好");
            assert_eq!(search.cursor(), "你é".len());
            assert_eq!(search.matches.len(), 7);
            assert_eq!(search.current, Some(1));
            for (id, _) in windows {
                assert_eq!(
                    app.registry.windows[&id].tab_states[0].search.as_ref().unwrap().query,
                    if id == source_window { "你é🙂好" } else { "other" }
                );
                assert!(app.registry.windows[&id].notification.is_none());
            }
            assert_eq!(
                app.registry.windows[&source_window]
                    .copy_mode
                    .as_ref()
                    .is_some_and(CopyModeState::is_read_only),
                read_only
            );
        }
        // An explicit removed window is refused rather than using cached focus or main's open search.
        let closed = app.__test_seed_child_window(&["closed"]);
        app.registry.remove_window(closed);
        assert!(!app.run_action_for_window(&Action::PasteFromClipboard, closed));
        assert_eq!((app.__test_drain_pty_writes(), submitted.take()), (Vec::new(), Vec::new()));
        for (id, pane) in windows {
            assert_eq!(
                app.registry.windows[&id].tab_states[0].search.as_ref().unwrap().query,
                if id == source_window { "你é🙂好" } else { "other" }
            );
            assert_eq!(app.registry.windows[&id].panes[&pane].viewport_top_abs, Some(3));
            assert!(app.registry.windows[&id].notification.is_none());
        }
        assert_eq!(app.registry.frontmost_window, Some(other_window));
    }
}

/// `send_text` takes the route of typed text: the source window's pane and its broadcast
/// receivers get it, an open search field takes it instead, and READONLY sends nothing, whether
/// the action comes from a key or a menu.
#[cfg(any(windows, unix))]
#[test]
fn real_pty_send_text_follows_typed_text_and_readonly_refuses_it() {
    if isolated() {
        return;
    }
    let action = Action::SendText(sonicterm_types::TypedText("ls\r".into()));
    for source_index in 0..2 {
        let (mut app, windows) = input_test_windows();
        app.__test_enable_pty_write_log();
        let (source_window, source) = windows[source_index];
        app.registry.frontmost_window = Some(source_window);
        app.wait_for_input_queues();
        assert!(app.run_action_for_window(&action, source_window));
        assert!(app.run_action(&action));
        let typed = (source, b"ls\r".to_vec());
        assert_eq!(app.__test_drain_pty_writes(), [typed.clone(), typed.clone()]);

        app.interaction.broadcast =
            BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
        app.wait_for_input_queues();
        assert!(app.run_action_for_window(&action, source_window));
        let mut reached: Vec<_> = app.__test_drain_pty_writes();
        assert_eq!(reached.remove(0), typed, "the source comes first");
        let peers: std::collections::BTreeSet<_> =
            windows.iter().map(|(_, pane)| *pane).filter(|pane| *pane != source).collect();
        assert_eq!(
            reached.iter().map(|(pane, _)| *pane).collect::<Vec<_>>(),
            Vec::from_iter(peers)
        );

        app.registry.windows.get_mut(&source_window).unwrap().tab_states[0].search =
            Some(SearchState::new());
        assert!(app.run_action_for_window(&action, source_window));
        let tab = &app.registry.windows[&source_window].tab_states[0];
        assert_eq!(tab.search.as_ref().unwrap().query, "ls", "the field owns typed text");
        assert_eq!(app.__test_drain_pty_writes(), []);

        app.registry.windows.get_mut(&source_window).unwrap().tab_states[0].search = None;
        app.registry.windows.get_mut(&source_window).unwrap().copy_mode =
            Some(CopyModeState::read_only_at((0, 0)));
        assert!(app.run_action_for_window(&action, source_window));
        assert!(app.run_action(&action));
        assert_eq!(app.__test_drain_pty_writes(), [], "READONLY sends nothing");
    }
}

/// `clear_scrollback` drops the source pane's history and keeps its screen; a view scrolled into
/// that history returns to the live rows. The alternate screen has no history, so nothing changes.
#[test]
fn clear_scrollback_empties_history_and_keeps_the_screen() {
    let screen = |grid: &Grid| -> Vec<String> {
        grid.rows_iter().map(|row| row.iter().map(|cell| cell.ch).collect()).collect()
    };
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["child"]);
    let main = app.registry.main_window_id.unwrap();
    for window_id in [main, child] {
        let pane_id = app.registry.windows[&window_id].tab_states[0].active_pane;
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let (rows, baseline) = {
            let mut parser = pane.parser.lock();
            for line in 0..200 {
                let _ = parser.advance(format!("line {line}\r\n").as_bytes());
            }
            assert!(parser.grid().scrollback_len() > 10);
            let baseline = crate::app::viewport_anchor::ViewportBaseline::of(parser.grid());
            (screen(parser.grid()), baseline)
        };
        pane.set_viewport_top_at(baseline, Some(3));
        assert!(app.run_action_for_window(&Action::ClearScrollback, window_id));
        let pane = app.registry.pane(pane_id).unwrap();
        assert!(pane.follows_tail(), "the view follows live rows again");
        let mut parser = pane.parser.lock();
        assert_eq!(parser.grid().scrollback_len(), 0);
        assert_eq!(screen(parser.grid()), rows);

        for line in 0..200 {
            let _ = parser.advance(format!("line {line}\r\n").as_bytes());
        }
        let _ = parser.advance(b"\x1b[?1049h");
        drop(parser);
        assert!(app.run_action_for_window(&Action::ClearScrollback, window_id));
        let mut parser = app.registry.pane(pane_id).unwrap().parser.lock();
        let _ = parser.advance(b"\x1b[?1049l");
        assert!(parser.grid().scrollback_len() > 10, "the alternate screen clears nothing");
    }
}

/// A queued action for a closed window is refused and is not authority to change whichever window
/// now has focus.
#[test]
fn missing_explicit_action_source_cannot_fall_back_to_main() {
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let active = app.registry.windows[&main].tabs.active().unwrap().id;
    let missing = WindowId::from(7);
    assert!(!app.run_action_for_window(&Action::NewTab, missing));
    assert!(!app.run_action_for_window(&Action::CloseTab, missing));
    assert_eq!(app.registry.windows[&main].tabs.len(), 1);
    assert_eq!(app.registry.windows[&main].tabs.active().unwrap().id, active);
}

#[path = "test_hooks_keymap_field_fixture.rs"]
mod test_hooks_keymap_field_fixture;
use test_hooks_keymap_field_fixture::*;
