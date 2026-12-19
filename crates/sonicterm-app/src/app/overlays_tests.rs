use super::{command_palette_context, frozen_command_palette_context, App, WindowState};
use crate::app::{pane_overlay::OverlayTarget, visible_frame::DisplayFrame};
use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Action, Keymap};
use sonicterm_cfg::theme::Theme;
use sonicterm_ui::command_label::{disabled_reason, CommandContext, DisabledReason};
use sonicterm_ui::command_palette::PaletteEntry;
use sonicterm_ui::pane::Rect;
use sonicterm_ui::selection::Selection;
use std::sync::Arc;
use winit::keyboard::{Key, NamedKey};

#[test]
fn reopening_tab_selector_in_another_window_selects_its_first_tab() {
    // A fresh selector must discard the previous window's selected TabId, in both directions.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child", "peer"]);
    for window in [main, child, main, child] {
        app.open_tab_selector(window);
        let expected = app.registry.windows[&window].tabs.tabs()[0].id;
        assert!(
            matches!(app.interaction.command_palette.current(), Some(PaletteEntry::Tab { id, .. }) if *id == expected)
        );
        app.interaction.command_palette.close();
    }
}

#[test]
fn palette_input_is_owned_by_its_attached_window_only() {
    // Focus changes must not let main, child, or sibling IME edits mutate another window's palette.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    let sibling = app.__test_seed_child_window(&["sibling"]);
    for owner in [main, child, sibling] {
        app.open_tab_selector(owner);
        for source in [main, child, sibling] {
            assert_eq!(app.command_palette_owns_input(source), source == owner);
            let before = app.interaction.command_palette.query().to_string();
            let consumed = app.command_palette_handle_ime_in_window(
                source,
                &winit::event::Ime::Commit("x".into()),
            );
            assert_eq!(consumed, source == owner);
            if source != owner {
                assert_eq!(app.interaction.command_palette.query(), before);
            }
        }
        app.interaction.command_palette.close();
    }
}

/// Modal interception leaves a preexisting grid gesture latched and only consumes otherwise unowned motion.
#[test]
fn palette_pointer_event_preserves_existing_gesture_ownership() {
    use winit::event::{DeviceId, ElementState, MouseButton, WindowEvent};
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane = app.__test_seed_tab("main");
    let window_id = app.registry.main_window_id.unwrap();
    app.open_tab_selector(window_id);
    let release = WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        state: ElementState::Released,
        button: MouseButton::Left,
    };
    app.main_mut().unwrap().begin_pointer_press(
        super::super::PointerCell { pane_id: pane, row: 0, col: 0, pixel: (0, 0) },
        sonicterm_vt::vt::MouseTracking::Button,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
    );
    assert!(!app.command_palette_handle_pointer_event(window_id, &release));
    assert!(app.main().unwrap().pointer_gesture.is_some());
    app.main_mut().unwrap().pointer_gesture = None;
    app.main_mut().unwrap().mouse_down = true;
    assert!(!app.command_palette_handle_pointer_event(window_id, &release));
    app.main_mut().unwrap().mouse_down = false;
    assert!(app.command_palette_handle_pointer_event(window_id, &release));
    assert!(app.interaction.command_palette.is_open());
    let child = app.__test_seed_child_window(&["child"]);
    assert!(!app.command_palette_handle_pointer_event(child, &release));
    assert!(!app.command_palette_handle_pointer_event(window_id, &WindowEvent::Focused(false)));
    assert!(app.__test_pty_write_log().is_empty());
}

/// A missing selection keeps Copy visible without dispatching it or closing the palette.
#[test]
fn disabled_copy_keeps_the_palette_open_and_clipboard_unchanged() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    app.__test_set_memory_clipboard("keep clipboard");
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_palette_query("Copy to Clipboard");
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert!(app.__test_palette_open());
    assert_eq!(app.__test_memory_clipboard().as_deref(), Some("keep clipboard"));
}

/// Copy availability revalidates selected cells and does not wait for a contended parser.
#[test]
fn palette_copy_context_rejects_replaced_selection_and_busy_parser() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let parser = app.main().unwrap().panes[&pane_id].parser.clone();
    let selection = {
        let mut parser = parser.lock();
        parser.advance(b"copy me");
        let grid = parser.grid();
        let mut selection = Selection::new(0, 0);
        selection.extend(0, 3);
        selection
            .with_content_state(
                pane_id,
                grid.content_seq(),
                grid.is_alt(),
                grid.scrollback_evicted(),
            )
            .with_content_fingerprint(grid)
    };
    app.main_mut().unwrap().selection = Some(selection);
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_palette_query("Copy to Clipboard");
    app.refresh_command_palette_context();
    assert_eq!(
        app.interaction.command_palette.current(),
        Some(&PaletteEntry::Command(Action::CopyToClipboard))
    );
    parser.lock().advance(b"\rcopy me");
    app.refresh_command_palette_context();
    assert_eq!(
        app.interaction.command_palette.current(),
        Some(&PaletteEntry::Command(Action::CopyToClipboard))
    );
    let guard = parser.lock();
    assert!(
        super::command_palette_context(app.main().unwrap(), Some(guard.grid())).selection_available
    );
    app.refresh_command_palette_context();
    assert_eq!(
        app.interaction
            .command_palette
            .disabled_reason_for_visible_index(app.interaction.command_palette.selected()),
        Some(DisabledReason::NoSelection)
    );
    drop(guard);
    parser.lock().advance(b"\rnew text");
    app.refresh_command_palette_context();
    assert!(app.interaction.command_palette.current().is_none());
    app.__test_set_memory_clipboard("keep changed content out");
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert!(app.__test_palette_open());
    assert_eq!(app.__test_memory_clipboard().as_deref(), Some("keep changed content out"));
}

// The selected first line is already in history. The last line is live, so the producer
// must validate both the offscreen prefix and the visible suffix of the same range.
fn history_selection(window: &WindowState, pane_id: u64) -> Selection {
    let pane = &window.panes[&pane_id];
    let mut parser = pane.parser.lock();
    parser.advance(b"history\r\nlive");
    parser.grid_mut().scroll_up(1);
    let grid = parser.grid();
    assert_eq!(grid.scrollback_len(), 1);
    let mut selected = Selection::new(0, 0);
    selected.extend(1, 3);
    selected
        .with_content_state(pane_id, grid.content_seq(), grid.is_alt(), grid.scrollback_evicted())
        .with_content_fingerprint(grid)
}

// Use the same demand, local producer, and accepted Arc as display assembly. Compare the
// guarded result before applying the overlay so a producer-side clear cannot mask a mismatch.
fn prepare_palette_frame(window: &mut WindowState, epoch: u64) -> (DisplayFrame, CommandContext) {
    let pane_id = window.tab_states[window.tabs.active_index()].active_pane;
    let pane = window.panes.get_mut(&pane_id).unwrap();
    let key = pane.display_key();
    pane.request_overlay_view(key, pane_id, None, epoch, window.selection, None);
    crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.adopt_display_view());
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 960.0, 480.0))
        .unwrap()
        .expect("every visible pane has a committed view");
    assert!(frame.is_current(window));
    let entry = &frame.entries[frame.active_pos];
    assert_eq!(entry.id, pane_id);
    let pane = &window.panes[&pane_id];
    assert!(Arc::ptr_eq(&entry.view, pane.display_view().unwrap()));
    assert!(entry.view.payload.overlay.is_some());
    let parser = Arc::clone(&pane.parser);
    let images = Arc::clone(&pane.inline_images);
    let guard = parser.lock();
    let expected = command_palette_context(window, Some(guard.grid()));
    let _media = images.lock();
    let _work = pane
        .apply_view_overlay(
            key,
            &entry.view,
            OverlayTarget {
                pane_id,
                search: None,
                selection_epoch: epoch,
                selection: &mut window.selection,
                copy_range: None,
                anchor: &mut window.select_anchor,
                status: &mut window.sel_status,
            },
        )
        .expect("the exact committed selection demand applies");
    assert_eq!(frozen_command_palette_context(window, entry), expected);
    (frame, expected)
}

/// Both roles use the attached window's facts even while live stores are busy. The active
/// child is the second leaf, and READONLY disables Copy without discarding its valid range.
#[test]
fn frozen_palette_context_uses_the_active_owners_prepared_history() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let main_id = app.__test_seed_tab("main");
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child", "peer"]);
    assert!(app.__test_child_split_active_right(child));
    let child_id = app.__test_child_active_pane(child).unwrap();
    let [main_frame, child_frame] = [(main, main_id), (child, child_id)].map(|(owner, pane_id)| {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.reconcile_display_views();
        window.selection = Some(history_selection(window, pane_id));
        let (frame, expected) = prepare_palette_frame(window, 1);
        let entry = &frame.entries[frame.active_pos];
        assert!(entry.view.payload.grid.row_at_abs(0).is_none());
        assert!(entry.view.payload.grid.row_at_abs(1).is_some());
        assert!(expected.selection_available);
        assert_eq!(expected.tab_count, if owner == main { 1 } else { 2 });
        assert_eq!(disabled_reason(&Action::CopyToClipboard, &expected), None);
        if owner == child {
            assert_eq!(frame.active_pos, 1);
            assert!(expected.focus_available[0]);
            assert!(!frozen_command_palette_context(window, &frame.entries[0]).selection_available);
            window
                .set_copy_mode(Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0))));
            let guard = window.panes[&pane_id].parser.lock();
            let _media = window.panes[&pane_id].inline_images.lock();
            let readonly = frozen_command_palette_context(window, entry);
            assert_eq!(readonly, command_palette_context(window, Some(guard.grid())));
            assert!(readonly.read_only && readonly.selection_available);
            assert_eq!(
                disabled_reason(&Action::CopyToClipboard, &readonly),
                Some(DisabledReason::ReadOnly)
            );
        }
        frame
    });
    let main_window = app.registry.windows.get_mut(&main).unwrap();
    let foreign = &child_frame.entries[child_frame.active_pos];
    assert!(!frozen_command_palette_context(main_window, foreign).selection_available);
    main_window.hidden = true;
    let hidden =
        frozen_command_palette_context(main_window, &main_frame.entries[main_frame.active_pos]);
    assert_eq!(hidden, CommandContext::default());
    assert_eq!(hidden, command_palette_context(main_window, None));
}

/// Repainting identical text advances the producer's validated stamp. A comparison against
/// the original request would reject the applied range and accept a restored stale range.
#[test]
fn frozen_palette_context_tracks_the_applied_selection_not_the_original_request() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let window = app.main_mut().unwrap();
    let original = history_selection(window, pane_id);
    window.selection = Some(original);
    window.panes[&pane_id].parser.lock().grid_mut().row_mut(0)[0].ch = 'l';
    let (frame, expected) = prepare_palette_frame(window, 1);
    assert!(expected.selection_available);
    assert!(window.selection.unwrap().content_seq > original.content_seq);
    window.selection = Some(original);
    assert!(command_palette_context(window, None).selection_available);
    assert!(
        !frozen_command_palette_context(window, &frame.entries[frame.active_pos])
            .selection_available
    );
}

/// Empty anchors, an edited live suffix and ranges belonging to another pane must not
/// become copyable merely because an overlay and nonempty history exist.
#[test]
fn frozen_palette_context_rejects_empty_replaced_and_foreign_selections() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["child"]);
    let other_id = app.__test_child_active_pane(child).unwrap();
    let window = app.main_mut().unwrap();
    let selected = history_selection(window, pane_id);
    window.selection = Some(Selection { end: selected.start, ..selected });
    let (_, empty) = prepare_palette_frame(window, 1);
    assert!(!empty.selection_available);
    assert!(window.selection.unwrap().is_empty());
    window.selection = Some(Selection { pane_id: Some(other_id), ..selected });
    let (_, wrong) = prepare_palette_frame(window, 2);
    assert!(!wrong.selection_available);
    assert!(window.selection.is_none());
    window.selection = Some(selected);
    window.panes[&pane_id].parser.lock().grid_mut().row_mut(0)[0].ch = 'X';
    let (_, replaced) = prepare_palette_frame(window, 3);
    assert!(!replaced.selection_available);
    assert!(window.selection.is_none());
}

/// A still-valid edit is not the selection validated by this view. Reissuing the same range
/// at the same display key must not make the old Arc authoritative again.
#[test]
fn frozen_palette_context_fails_closed_on_selection_or_commit_mismatch() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let window = app.main_mut().unwrap();
    let selected = history_selection(window, pane_id);
    window.selection = Some(selected);
    // A committed grid alone carries no proof, even if the live parser could validate the range.
    let seed = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 960.0, 480.0)).unwrap().unwrap();
    let unprepared = &seed.entries[seed.active_pos];
    assert!(unprepared.view.payload.overlay.is_none());
    assert!(command_palette_context(window, None).selection_available);
    assert!(!frozen_command_palette_context(window, unprepared).selection_available);
    let (first, _) = prepare_palette_frame(window, 1);
    let stale = &first.entries[first.active_pos];
    let parser = Arc::clone(&window.panes[&pane_id].parser);
    let mut edit = selected;
    edit.extend(1, 1);
    window.selection = Some(edit.with_content_fingerprint(parser.lock().grid()));
    assert!(command_palette_context(window, None).selection_available);
    assert!(!frozen_command_palette_context(window, stale).selection_available);
    window.selection = None;
    assert!(!frozen_command_palette_context(window, stale).selection_available);
    window.selection = Some(selected);
    let (second, _) = prepare_palette_frame(window, 2);
    let current = &second.entries[second.active_pos];
    assert_eq!(current.view.key(), stale.view.key());
    assert!(!Arc::ptr_eq(&current.view, &stale.view));
    assert!(!first.is_current(window));
    assert!(!frozen_command_palette_context(window, stale).selection_available);
    assert!(frozen_command_palette_context(window, current).selection_available);
    window.panes[&pane_id].display_changed();
    assert!(!second.is_current(window));
    assert!(!frozen_command_palette_context(window, current).selection_available);
}

/// Admit before the worker can open a synchronized update. Stage and apply the real selection
/// demand so palette checks cannot fail merely because the active overlay was never prepared.
#[cfg(any(windows, unix))]
fn palette_projection(
    child: bool,
    wrong_owner: bool,
    synchronized: bool,
) -> (App, winit::window::WindowId, DisplayFrame) {
    use crate::app::redraw::redraw_dispatch_tests::{at_ms, paced_owners, set_fake_now};
    use std::time::Duration;

    let base = crate::app::sync_clock::origin() + Duration::from_secs(3600);
    let (mut app, main, other) = paced_owners(base);
    let (owner, peer) = if child { (other, main) } else { (main, other) };
    if child {
        assert!(app.__test_child_split_active_right(owner));
    }
    // Open before the selection exists. A headless main has no native window to identify;
    // no foreground uses the main attachment. The peer has a different tab count and IDs.
    let attached = (child != wrong_owner).then_some(other);
    app.__test_set_frontmost_window(attached);
    app.toggle_command_palette();
    assert_eq!(app.__test_palette_attached_window(), attached);
    assert_eq!(app.command_palette_owns_input(owner), !wrong_owner);
    app.__test_set_frontmost_window(Some(peer));
    let palette = &mut app.interaction.command_palette;
    let copy = palette
        .visible()
        .iter()
        .position(|entry| **entry == PaletteEntry::Command(Action::CopyToClipboard))
        .expect("Copy remains visible when disabled");
    assert!(palette.select_visible_index(copy));
    assert_eq!(palette.disabled_reason_for_visible_index(copy), Some(DisabledReason::NoSelection));
    assert!(palette.current().is_none());

    let count = app.counts_selection();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.reconcile_display_views();
    window.redraw.last_present = Some(base);
    let active = window.tab_states[window.tabs.active_index()].active_pane;
    let key = window.panes[&active].display_key();
    let selected = history_selection(window, active);
    window.set_selection(Some(selected));
    let epoch = window.redraw.selection_epoch;
    window.request_active_overlay(epoch, count);
    set_fake_now(at_ms(base, 100));
    assert!(app.admit_published_redraw(owner, active, key));
    let now = at_ms(base, 101);
    set_fake_now(now);
    let bytes: &[u8] = if synchronized {
        b"\x1b[?2026h\x1b]1;frozen label\x07"
    } else {
        b"\x1b]1;frozen label\x07"
    };
    app.__test_pane_worker(owner, active).unwrap().batch(bytes, now);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let pane = window.panes.get_mut(&active).unwrap();
    // A local capture refuses open updates. Take the worker's exact slot to test the final gate.
    pane.service_overlay_on_worker(active);
    let view = pane.take_ready_view(key).expect("worker prepared the selection");
    pane.install_display_view(&view);
    let frame = DisplayFrame::capture(window, Rect::new(0.0, 0.0, 960.0, 480.0)).unwrap().unwrap();
    assert_eq!(frame.active_pos, usize::from(child));
    let entry = &frame.entries[frame.active_pos];
    assert_eq!(entry.id, active);
    assert!(entry.view.payload.grid.row_at_abs(0).is_none());
    assert_eq!(entry.view.payload.grid.row_at_abs(1).unwrap()[0].ch, 'l');
    assert_eq!(entry.view.payload.facts.icon_title(), Some("frozen label"));
    let _ = window.apply_active_overlay(entry, epoch, count).unwrap();
    assert!(frozen_command_palette_context(window, entry).selection_available);
    assert!(frame.is_current(window));
    assert_eq!(window.projected_sync_defers(&frame, now), synchronized);
    (app, owner, frame)
}

/// Check both palette inputs in the callback. Isolation bounds a blocking regression;
/// the dispatch tally covers counted probes, not the event-time raw try-lock.
#[cfg(any(windows, unix))]
fn check_palette_projection(child: bool) {
    use crate::app::frame_counters::{DispatchScope, DispatchTotals};
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};
    use sonicterm_render_model::{InlineImage, SnapshotSource};
    use std::sync::atomic::Ordering;

    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, owner, frame) = palette_projection(child, false, false);
    let window = &app.registry.windows[&owner];
    let active = frame.entries[frame.active_pos].id;
    let old_title = window.tabs.active().unwrap().title.clone();
    let parsers: Vec<_> =
        frame.entries.iter().map(|entry| Arc::clone(&window.panes[&entry.id].parser)).collect();
    let images: Vec<_> = frame
        .entries
        .iter()
        .map(|entry| Arc::clone(&window.panes[&entry.id].inline_images))
        .collect();
    // Lock order: hold all visible parsers in layout order before any media store.
    let mut live: Vec<_> = parsers.iter().map(|parser| parser.lock()).collect();
    let parser = &mut live[frame.active_pos];
    parser.grid_mut().row_mut(0)[0].ch = 'X';
    parser.advance(b"\x1b]1;live label\x07");
    assert!(!command_palette_context(window, Some(parser.grid())).selection_available);
    let totals = Arc::new(DispatchTotals::default());
    let scope = DispatchScope::enter(Some(Arc::clone(&totals)));
    let outcome = app
        .present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                let mut media: Vec<_> =
                    images.iter().map(|store| store.try_lock().unwrap()).collect();
                media[frame.active_pos].push(InlineImage {
                    id: active,
                    scroll_mark: 0,
                    row: 0,
                    col: 0,
                    width: 1,
                    height: 1,
                    bgra: Arc::from([0, 0, 0, 255]),
                    kitty: None,
                });
                assert_eq!(source.active, active);
                source.lend(|panes| {
                    let pane = &panes[frame.active_pos];
                    assert!(pane.is_active && pane.id == active);
                    assert_eq!(pane.grid.row_at_abs(1).unwrap()[0].ch, 'l');
                    assert!(pane.inline_images.is_empty());
                });
                let tabs = &app.registry.windows[&owner].tabs;
                assert_eq!(tabs.active_title_body().as_deref(), Some("frozen label"));
                assert_ne!(tabs.active().unwrap().title, old_title);
                let palette = &app.interaction.command_palette;
                let entries: Vec<_> = palette
                    .visible()
                    .into_iter()
                    .filter_map(|entry| match entry {
                        PaletteEntry::Tab { id, title, position } => {
                            Some((*id, title.as_str(), *position))
                        }
                        _ => None,
                    })
                    .collect();
                let expected: Vec<_> = tabs
                    .tabs()
                    .iter()
                    .enumerate()
                    .map(|(position, tab)| (tab.id, tab.title.as_str(), position))
                    .collect();
                assert_eq!(entries.len(), if child { 2 } else { 1 });
                assert_eq!(
                    (palette.current(), entries),
                    (Some(&PaletteEntry::Command(Action::CopyToClipboard)), expected)
                );
                FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
            },
            |_, _| panic!("no receipt to clear"),
        )
        .unwrap();
    drop(scope);
    drop(live);
    assert!(matches!(outcome, Some(PresentOutcome::Presented)));
    assert_eq!(totals.locks.load(Ordering::Relaxed), 0);
    assert_eq!(totals.wait.snapshot().count(), 0);
}

/// A main palette follows its frozen selection and title even with the child frontmost.
#[cfg(any(windows, unix))]
#[test]
fn projected_palette_main_refreshes_copy_and_tabs_before_render() {
    check_palette_projection(false);
}

/// A child palette must use its active second leaf and retain both child tab targets.
#[cfg(any(windows, unix))]
#[test]
fn projected_palette_child_refreshes_copy_and_tabs_before_render() {
    check_palette_projection(true);
}

/// The dispatch tally cannot see the event-time raw try-lock. Keep that path and direct live
/// resource probes out of the projection bridge; the frozen context has its own source guard.
#[test]
fn projected_palette_bridge_excludes_event_time_refresh() {
    let (_, code) = crate::app::source_scan_support::code_views(include_str!("visible_frame.rs"));
    let (_, method) = code.split_once("fn present_projected(").unwrap();
    let (body, _) = method.split_once("\n    }\n").unwrap();
    for word in body.split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
    {
        assert!(
            !matches!(
                word,
                "command_palette_context"
                    | "refresh_command_palette_context"
                    | "parser"
                    | "inline_images"
                    | "lock_parser"
                    | "try_snapshot"
            ) && !word.starts_with("try_lock"),
            "projected palette uses {word}"
        );
    }
}

/// The presentation identity includes command context. Compare actual rows as well, so neither
/// an inactive palette nor a rejected projection can silently replace a tab title or identity.
#[cfg(any(windows, unix))]
#[test]
fn projected_palette_respects_closed_foreign_stale_and_sync_gates() {
    use sonicterm_gpu::core::{FrameOutcome, PresentOutcome};

    if crate::app::pty_test_support::isolated() {
        return;
    }
    for child in [false, true] {
        for case in ["closed", "foreign", "stale", "sync"] {
            let (mut app, owner, frame) =
                palette_projection(child, case == "foreign", case == "sync");
            if case == "closed" {
                app.interaction.command_palette.close();
            }
            if case == "stale" {
                app.registry.windows[&owner].panes[&frame.entries[0].id].display_changed();
                assert!(!frame.is_current(&app.registry.windows[&owner]));
            }
            let state = |app: &App| {
                let palette = &app.interaction.command_palette;
                (
                    palette.is_open(),
                    palette.presentation_hash(),
                    palette.current().cloned(),
                    palette.visible().into_iter().cloned().collect::<Vec<_>>(),
                )
            };
            let before = state(&app);
            let admitted = matches!(case, "closed" | "foreign");
            let outcome = app
                .present_projected(
                    owner,
                    &frame,
                    &Default::default(),
                    &Default::default(),
                    |app, _| {
                        assert!(admitted, "{case} frame reached the renderer");
                        assert_eq!(state(app), before, "{case}");
                        FrameOutcome { outcome: PresentOutcome::Presented, receipts: Vec::new() }
                    },
                    |_, _| panic!("no receipt to clear"),
                )
                .unwrap();
            assert_eq!(outcome.is_some(), admitted, "{case}");
            assert_eq!(state(&app), before, "{case}");
        }
    }
}

/// A presented palette can show Copy while newer output waits. Enter must revalidate the
/// live range and preserve the clipboard, not dispatch the frozen command.
#[test]
fn frozen_palette_context_never_authorizes_event_time_copy() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    app.__test_set_memory_clipboard("untouched");
    let window = app.main_mut().unwrap();
    window.selection = Some(history_selection(window, pane_id));
    let (frame, context) = prepare_palette_frame(window, 1);
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_palette_query("Copy to Clipboard");
    let pane = &app.main().unwrap().panes[&pane_id];
    pane.parser.lock().grid_mut().row_mut(0)[0].ch = 'X';
    crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(frame.is_current(app.main().unwrap()));
    let display =
        frozen_command_palette_context(app.main().unwrap(), &frame.entries[frame.active_pos]);
    assert_eq!(display, context);
    app.interaction.command_palette.set_context(display);
    assert_eq!(
        app.interaction.command_palette.current(),
        Some(&PaletteEntry::Command(Action::CopyToClipboard))
    );
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert!(app.__test_palette_open());
    assert!(app.interaction.command_palette.current().is_none());
    assert_eq!(app.__test_memory_clipboard().as_deref(), Some("untouched"));
}

/// Held mutexes prove availability under contention but cannot reveal an ignored try-lock.
/// Guard the frozen entry point against probing live stores or delegating to the guarded path.
#[test]
fn frozen_palette_context_does_not_probe_live_resources() {
    let source = include_str!("overlays.rs").replace("\r\n", "\n");
    let (_, body) = source.split_once("fn frozen_command_palette_context(").unwrap();
    let (body, _) = body.split_once("\n}").unwrap();
    // Inspect whole identifiers so a shared builder with a longer name is not a false hit.
    for line in body.lines() {
        let code = line.split_once("//").map_or(line, |(code, _)| code);
        for word in
            code.split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        {
            assert!(
                !matches!(
                    word,
                    "parser"
                        | "inline_images"
                        | "lock"
                        | "lock_parser"
                        | "command_palette_context"
                        | "revalidate_selection"
                        | "as_text"
                ) && !word.starts_with("try_lock"),
                "frozen context accesses {word}"
            );
        }
    }
}

/// Palette availability follows its attached child, not a different frontmost window's tab count.
#[test]
fn palette_context_keeps_its_attached_window_and_rejects_vanished_tabs() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["one", "two"]);
    app.__test_set_frontmost_window(Some(child));
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.__test_set_frontmost_window(app.registry.main_window_id);
    app.__test_set_palette_query("Activate Tab 2");
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::ArrowLeft)));
    assert_eq!(
        app.interaction.command_palette.current(),
        Some(&PaletteEntry::Command(Action::ActivateTab(1)))
    );
    assert_eq!(app.__test_palette_attached_window(), Some(child));
    assert!(app.__test_remove_window(child));
    assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
    assert!(app.__test_palette_open());
    assert_eq!(app.main_tabs().unwrap().len(), 1);
    assert!(app.interaction.command_palette.current().is_none());
}

/// READONLY on the attached child blocks destructive palette commands before source dispatch.
#[test]
fn readonly_palette_cannot_close_a_tab_or_enter_a_mutating_submode() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["one", "two"]);
    app.__test_set_frontmost_window(Some(child));
    assert!(app.run_action(&Action::OpenCommandPalette));
    app.registry.windows.get_mut(&child).unwrap().copy_mode =
        Some(sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0)));
    app.__test_set_frontmost_window(app.registry.main_window_id);
    for query in ["Close Tab", "Rename Active Tab", "Update Tab Color"] {
        app.__test_set_palette_query(query);
        assert!(app.__test_command_palette_handle_key(&Key::Named(NamedKey::Enter)));
        assert!(app.__test_palette_open());
        assert_eq!(
            app.interaction.command_palette.mode(),
            sonicterm_ui::command_palette::CommandPaletteMode::Commands
        );
        assert_eq!(app.registry.windows.get(&child).unwrap().tabs.len(), 2);
    }
}
