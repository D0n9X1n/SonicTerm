//! Source-window keyboard, IME, focus, modifier and copy-mode key routing
//! shared by the main and child windows.

use sonicterm_cfg::keymap::Action;
use sonicterm_gpu::core::GpuRenderer;
use sonicterm_grid::grid::{CellFlags, Grid};
use sonicterm_ui::copy_mode::CopyModeState;
use sonicterm_ui::selection::plain_text_from_grid_range;
use winit::{
    event::{ElementState, Ime, KeyEvent},
    keyboard::{Key, ModifiersState, NamedKey},
    window::WindowId,
};

use super::key_encoding::{key_event_to_string, key_event_to_strings};
use super::window_event::{
    is_quit_chord, pointer_route_bytes, take_focus_loss_pointer_release, terminal_repeat_targets,
    PointerReportKind,
};
use super::{App, PtyInputSource};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowKeyOwner {
    Palette,
    Composition,
    Search,
    Copy,
    Terminal,
}

impl App {
    fn window_key_owner(&self, win_id: WindowId) -> Option<WindowKeyOwner> {
        let window = self.registry.windows.get(&win_id)?;
        Some(if self.command_palette_owns_input(win_id) {
            WindowKeyOwner::Palette
        } else if window.ime.is_composing() {
            // When: ime is composing, native preedit owns keys before any non-modal editor.
            WindowKeyOwner::Composition
        } else if window
            .tab_states
            .get(window.tabs.active_index())
            .is_some_and(|tab| tab.search.is_some())
        {
            // When: the active tab has search, its editor takes precedence over copy navigation.
            WindowKeyOwner::Search
        } else if window.copy_mode.is_some() {
            // When: copy_mode is present without an editor, it blocks terminal input.
            WindowKeyOwner::Copy
        } else {
            // When: no palette, composition, search, or copy_mode owns input, the terminal may receive it.
            WindowKeyOwner::Terminal
        })
    }

    /// Whether the terminal owns `win_id`'s input: no palette, composition, search or copy mode.
    pub(super) fn terminal_owns_keys(&self, win_id: WindowId) -> bool {
        self.window_key_owner(win_id) == Some(WindowKeyOwner::Terminal)
    }

    fn copy_mode_allows_keymap(&self, win_id: WindowId) -> bool {
        self.registry
            .windows
            .get(&win_id)
            .and_then(|window| window.copy_mode.as_ref())
            .is_some_and(|copy| copy.quick_select.is_none())
    }

    /// Route native keys through source-window owners while retaining accepted terminal holds, and
    /// return whether the window needs a frame for the key itself. A key only sent to a program
    /// changes nothing until its echo, which asks for its own frame: an earlier one would repeat
    /// the picture on screen and, under software pacing, delay the echo. Every other key answers
    /// `true`, since its owner may have changed the window.
    pub(super) fn handle_window_keyboard(
        &mut self,
        win_id: WindowId,
        event: &KeyEvent,
        is_synthetic: bool,
    ) -> bool {
        let Some(modifiers) = self.registry.windows.get(&win_id).map(|window| window.modifiers)
        else {
            // When: win_id is absent, a stale native event cannot borrow the main window's state.
            return true;
        };
        if event.state == ElementState::Released {
            // When: event is Released, complete only destinations that admitted its physical press.
            let targets = self.registry.windows.get_mut(&win_id).and_then(|window| {
                window.redraw.priority.release();
                super::keyboard_protocol::take_release_routes(
                    &mut window.pty_pressed_keys,
                    event.physical_key,
                    is_synthetic,
                )
            });
            if let Some(mut targets) = targets {
                let writes = self.encoded_terminal_key_writes(
                    event,
                    modifiers,
                    &targets.keys().copied().collect(),
                    Some(&mut targets),
                    is_synthetic,
                );
                self.dispatch_terminal_key_writes(writes, !is_synthetic);
            }
            return false;
        }
        let quit = key_event_to_string(event, modifiers)
            .is_some_and(|chord| is_quit_chord(&chord, self.keymap.lookup(&chord)));
        if !quit && self.status_focus_key(win_id, &event.logical_key, event.repeat) {
            // When: `status_focus_key` consumed the key, the strip owns focus: a held key's repeat
            // never reaches a pane through a retained route, and only quit passes through.
            return true;
        }
        if let Some(mut targets) = self.registry.windows.get(&win_id).and_then(|window| {
            terminal_repeat_targets(&window.pty_pressed_keys, event.physical_key, event.repeat)
        }) {
            // When: targets retains an accepted hold, local overlays cannot redirect its repeats.
            let writes = self.encoded_terminal_key_writes(
                event,
                modifiers,
                &targets.keys().copied().collect(),
                Some(&mut targets),
                is_synthetic,
            );
            if let Some(window) = self.registry.windows.get_mut(&win_id) {
                window.pty_pressed_keys.insert(event.physical_key, targets);
            }
            self.dispatch_pressed_keys(win_id, event.physical_key, true, is_synthetic, writes);
            return false;
        }
        if let Some(chord) = key_event_to_string(event, modifiers) {
            // When: key_event_to_string resolves a chord, check quit before any local input owner.
            if is_quit_chord(&chord, self.keymap.lookup(&chord)) {
                // When: chord requests quit, its confirmation belongs to the originating window.
                self.on_quit_chord_pressed(win_id, event.repeat);
                return true;
            }
        }
        match self.window_key_owner(win_id) {
            Some(WindowKeyOwner::Palette) => {
                // When: Palette owns this window, only its toggle bypasses palette editing.
                let toggle = key_event_to_string(event, modifiers)
                    .and_then(|chord| self.keymap.lookup(&chord))
                    == Some(&Action::OpenCommandPalette);
                if toggle {
                    self.run_action_for_window(&Action::OpenCommandPalette, win_id);
                } else {
                    // When: toggle is false, the attached palette consumes native text and edits.
                    self.command_palette_handle_key(event);
                }
                return true;
            }
            Some(WindowKeyOwner::Composition) => {
                // When: Composition owns input, the OS IME supplies text and Escape only cancels preedit.
                if event.logical_key == Key::Named(NamedKey::Escape) {
                    if let Some(window) = self.registry.windows.get_mut(&win_id) {
                        window.ime.cancel();
                    }
                }
                return true;
            }
            Some(WindowKeyOwner::Search) => {
                // When: Search owns input, field edits precede non-edit keymap actions and READONLY navigation.
                use super::field_input::FieldCommand;
                let command = super::field_input::field_command_for_event(event, modifiers);
                if let Some(command @ (FieldCommand::SelectAll | FieldCommand::Extend(_))) = command
                {
                    // When: command only selects, apply it without a rescan or keymap dispatch.
                    self.search_apply_selection_command(win_id, command);
                    return true;
                }
                let text_edit = command.is_some()
                    || super::text_edit::printable_event_text(event, modifiers).is_some();
                if !text_edit {
                    // When: text_edit is absent, search permits a non-edit binding without typing its key.
                    use super::field_input::FieldBinding;
                    // Clipboard may match any alias; other actions keep the first-alias rule, and an
                    // earlier non-clipboard match keeps precedence over a later clipboard alias.
                    let binding = match super::field_input::first_field_binding(
                        &self.keymap,
                        event,
                        modifiers,
                    ) {
                        FieldBinding::Clipboard { chord, action } => Some((chord, action)),
                        FieldBinding::Other { chord, action, primary: true }
                            if !super::field_input::search_keeps_key(&action) =>
                        {
                            Some((chord, action))
                        }
                        FieldBinding::Other { .. } | FieldBinding::Unbound => None,
                    };
                    if let Some((chord, action)) = binding {
                        // When: binding resolves chord to a non-search action, search dispatches it instead of typing its key.
                        if super::keymap_dispatch::terminal_input_passthrough_binding(
                            &chord, &action,
                        ) {
                            // When: terminal_input_passthrough_binding accepts chord, search consumes Alt+V without paste or text.
                            return true;
                        }
                        // The action dispatches on the source window without terminal fallback.
                        self.run_action_for_window(&action, win_id);
                        return true;
                    }
                }
                self.search_handle_key(win_id, event, modifiers);
                return true;
            }
            Some(WindowKeyOwner::Copy) => {
                // When: Copy owns input, quick-select hints remain local and other copy modes permit only safe actions.
                if self.copy_mode_allows_keymap(win_id) {
                    // When: copy_mode_allows_keymap excludes quick-select, safe actions can precede navigation.
                    for chord in key_event_to_strings(event, modifiers) {
                        if let Some(action) = self.keymap.lookup(&chord).cloned() {
                            // When: keymap resolves action, only the READONLY whitelist may bypass copy mode.
                            if super::keymap_dispatch::read_only_allows_action(&action)
                                && self.run_action_for_window(&action, win_id)
                            {
                                // When: action is permitted and consumed, it cannot also navigate copy mode.
                                return true;
                            }
                        }
                    }
                }
                self.handle_window_copy_key(win_id, &event.logical_key);
                return true;
            }
            Some(WindowKeyOwner::Terminal) => {
                // When: Terminal owns this window, configured bindings still precede protocol encoding.
                if self.is_memory_report_window(win_id) {
                    // When: win_id is the Memory Usage report, its own keys and the gate handle the
                    // press, and nothing is encoded because its pane has no shell.
                    let chords = key_event_to_strings(event, modifiers);
                    self.handle_memory_report_key(win_id, &chords, event.repeat);
                    return true;
                }
                if self.is_about_window(win_id) {
                    // When: win_id is the About window, its own keys and the gate handle the press,
                    // and nothing is encoded because its pane has no shell.
                    let chords = key_event_to_strings(event, modifiers);
                    self.handle_about_key(win_id, &chords, event.repeat);
                    return true;
                }
            }
            None => {
                // When: win_id disappeared, do not substitute another input owner.
                return true;
            }
        }
        for chord in key_event_to_strings(event, modifiers) {
            if let Some(action) = self.keymap.lookup(&chord).cloned() {
                // When: keymap resolves action, dispatch only after preserving platform passthrough bindings.
                if super::keymap_dispatch::terminal_input_passthrough_binding(&chord, &action) {
                    // When: chord is a platform passthrough, retain it for the terminal encoder.
                    continue;
                }
                if self.run_action_for_window(&action, win_id) {
                    // When: action consumed input, terminal encoding must not duplicate it.
                    return true;
                }
            }
        }
        if event.repeat {
            // When: repeat has no accepted hold, it cannot acquire the currently active terminal.
            return false;
        }
        let Some(active_pane) = self.registry.windows.get(&win_id).and_then(|window| {
            window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane)
        }) else {
            // When: win_id has no active tab, there is no source pane for input or broadcast.
            return true;
        };
        let targets = self.terminal_key_targets(active_pane);
        let writes =
            self.encoded_terminal_key_writes(event, modifiers, &targets, None, is_synthetic);
        if writes.is_empty() {
            // When: writes is empty, as for a modifier alone, the program receives nothing and no view changes.
            return false;
        }
        let delivered =
            self.dispatch_pressed_keys(win_id, event.physical_key, false, is_synthetic, writes);
        self.settle_terminal_press(
            win_id,
            active_pane,
            (event.physical_key, &event.logical_key),
            modifiers,
            delivered,
        )
    }

    /// Apply what a press sent to `active_pane` changes in its window: Enter returns the view to live
    /// output, and every key but a modifier clears the selection. Returns whether the window needs a
    /// frame for either, or because every destination refused the key.
    fn settle_terminal_press(
        &mut self,
        win_id: WindowId,
        active_pane: u64,
        (physical, logical): (winit::keyboard::PhysicalKey, &Key),
        modifiers: ModifiersState,
        delivered: super::keyboard_protocol::KeyRoutes,
    ) -> bool {
        if delivered.is_empty() {
            // When: delivered is empty, refused input must not clear selection or move the viewport.
            return true;
        }
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id disappeared, accepted peer routes cannot mutate a replacement window.
            return true;
        };
        window.pty_pressed_keys.insert(physical, delivered);
        let mut changed = false;
        // Only accepted input changes the view. Viewport and selection identity carry this change
        // to the frame without dirtying hidden grids.
        if *logical == Key::Named(NamedKey::Enter) && !modifiers.shift_key() {
            // A release replaces the published view, which costs a frame even where nothing moves, so
            // a pane at its live tail keeps its view. Its own held scrollbar thumb still has to yield.
            let thumb_held =
                window.thumb_binding.as_ref().is_some_and(|thumb| thumb.is_of(active_pane));
            if let Some(pane) = window.panes.get_mut(&active_pane) {
                if thumb_held || !pane.follows_tail() {
                    changed |= pane.release_viewport();
                }
            }
        }
        if !matches!(logical, Key::Named(named) if super::key_encoding::is_modifier_key(*named)) {
            changed |= window.selection.is_some();
            window.set_selection(None);
        }
        changed
    }

    /// Apply source modifiers and refresh that window's existing target hover.
    pub(super) fn handle_window_modifiers_changed(
        &mut self,
        win_id: WindowId,
        modifiers: ModifiersState,
    ) {
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id is gone, its modifiers cannot affect the main window or a peer.
            return;
        };
        window.modifiers = modifiers;
        // Only the hovered target shows a modifier, and its refresh asks for the frame it needs.
        self.refresh_target_hover(win_id);
    }

    /// Apply native focus and release only the source window's held input owners.
    pub(super) fn handle_window_focus_changed(&mut self, win_id: WindowId, focused: bool) {
        if !self.registry.windows.contains_key(&win_id) {
            // When: win_id is gone, late focus cannot touch another terminal.
            return;
        }
        if !focused {
            // Losing focus ends strip focus, so the next keys go to the terminal.
            self.end_status_focus(win_id);
        }
        if !focused {
            self.release_window_native_keys(win_id);
        }
        if focused {
            self.registry.set_frontmost(Some(win_id));
        } else if self.registry.frontmost_window == Some(win_id) {
            // When: win_id still owns focus, clear it without cancelling a sibling's newer focus event.
            self.registry.set_frontmost(None);
        }
        let mut pointer_release = None;
        let mut secondary_release = None;
        let mut focus_report = None;
        if let Some(window) = self.registry.windows.get_mut(&win_id) {
            if focused {
                window.ime_cursor_throttle.reset();
                if std::mem::take(&mut window.attention_asked) {
                    // The window was visited. X11 keeps the hint until it is withdrawn.
                    if let Some(native) = window.window.as_ref() {
                        native.request_user_attention(None);
                    }
                }
            }
            window.ime.cancel();
            if !focused {
                // Native button-up may never arrive after blur; consume the source's latched gesture.
                pointer_release =
                    take_focus_loss_pointer_release(&mut window.pointer_gesture, window.modifiers)
                        .and_then(|route| {
                            pointer_route_bytes(route, PointerReportKind::LeftRelease)
                        });
                secondary_release = window.take_secondary_release();
                // Focus loss ends the drag's hold, so the bar's fade can start.
                window.cancel_thumb();
                window.end_scrollbar_drag(
                    self.config.appearance.scrollbar,
                    std::time::Instant::now(),
                );
                window.splitter_drag = None;
                window.pressed_close = None;
                window.mouse_down = false;
                window.invalidate_path_hover();
            }
            if let Some(renderer) = window.renderer.as_mut() {
                renderer.set_window_focused(focused);
            }
            // A focus edge restarts the idle background trim's wait, so a window just left behind
            // is not trimmed and redrawn at once.
            window.redraw.focus_changed_at = Some((self.dispatch_clock)());
            if !focused {
                // A late blur may arrive after a sibling has already taken ownership.
                window.redraw.priority.invalidate();
            }
            if window.test_renderer_focus_marker.is_some() {
                window.test_renderer_focus_marker = Some(focused);
            }
            // Focus reaches the renderer as a damage class (cursor rows and tab bar), so no pane
            // is dirtied. Reporting comes from the active pane's published modes, so a pane that is
            // parsing heavy output never holds up the event loop, which every window shares.
            if let Some(active_pane) =
                window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane)
            {
                let enabled = window
                    .panes
                    .get(&active_pane)
                    .is_some_and(|pane| pane.pointer_modes().focus_reporting());
                if enabled {
                    let bytes: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
                    focus_report = Some((active_pane, bytes.to_vec()));
                }
            }
            // IME stays enabled; focus-in resets only its caret throttle to avoid native context churn.
            window.request_window_redraw();
        }
        // Focus is applied on its native event, not sampled by the next frame: a blur clears every
        // pane's focus, so a refocus between two redraws is still an edge that acknowledges.
        self.acknowledge_focused_status_in(win_id);
        if let Some((pane_id, bytes)) = pointer_release {
            self.write_to_pane(pane_id, bytes, PtyInputSource::PointerButton);
        }
        if let Some((pane_id, bytes)) = secondary_release {
            self.write_to_pane(pane_id, bytes, PtyInputSource::PointerButton);
        }
        if let Some((pane_id, bytes)) = focus_report {
            self.write_to_pane(pane_id, bytes, PtyInputSource::FocusReport);
        }
    }
}

/// The input owner an IME commit in a window reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImeRoute {
    /// The command palette attached to this window.
    Palette,
    /// The active tab's open search field.
    Search,
    /// Copy mode: the commit is dropped.
    CopyMode,
    /// The active pane's PTY.
    Pane,
}

impl App {
    pub(super) fn handle_window_copy_key(&mut self, win_id: WindowId, key: &Key) {
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id has disappeared, copy navigation cannot select a peer's grid.
            return;
        };
        // Navigation continues the current owner; only a fresh entry revokes prior input.
        let Some(state) = window.copy_mode.as_mut() else {
            // When: copy_mode is absent, this window has no copy input owner.
            return;
        };
        let Some(active_pane) =
            window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane)
        else {
            // When: the active tab is absent, retain state until the source topology is available.
            return;
        };
        let Some(pane) = window.panes.get_mut(&active_pane) else {
            // When: active_pane is absent, preserve copy ownership rather than dropping it or choosing another pane.
            return;
        };
        let guard = crate::app::frame_counters::lock_parser(&pane.parser);
        let grid = guard.grid();
        let previous_range = state.selected_range();
        let mut should_copy = false;
        let mut should_exit = false;
        let mut copied_text = None;
        if let Some(quick_select) = state.quick_select.as_mut() {
            // When: quick_select owns key input, non-hint keys retain its table instead of navigating the grid.
            match key {
                Key::Named(NamedKey::Escape) => should_exit = true,
                Key::Named(NamedKey::Backspace) => quick_select.untype(),
                Key::Character(text) => {
                    if let Some(value) =
                        text.chars().next().and_then(|letter| quick_select.type_letter(letter))
                    {
                        copied_text = Some(value.to_owned());
                        should_exit = true;
                    }
                }
                _ => {}
            }
        } else {
            // When: quick_select is absent, copy navigation uses the source pane's retained grid.
            match key {
                Key::Named(NamedKey::Escape) => should_exit = true,
                Key::Named(NamedKey::Enter) if !state.is_read_only() => should_copy = true,
                Key::Named(NamedKey::ArrowLeft) => state.move_left(grid),
                Key::Named(NamedKey::ArrowRight) => state.move_right(grid),
                Key::Named(NamedKey::ArrowUp) => state.move_up(grid),
                Key::Named(NamedKey::ArrowDown) => state.move_down(grid),
                Key::Character(text) if text.eq_ignore_ascii_case("h") => state.move_left(grid),
                Key::Character(text) if text.eq_ignore_ascii_case("j") => state.move_down(grid),
                Key::Character(text) if text.eq_ignore_ascii_case("k") => state.move_up(grid),
                Key::Character(text) if text.eq_ignore_ascii_case("l") => state.move_right(grid),
                Key::Character(text) if text == "v" && !state.is_read_only() => {
                    state.start_select()
                }
                Key::Character(text) if text == "y" && !state.is_read_only() => should_copy = true,
                Key::Character(text) if text == "w" => state.move_word_fwd(grid),
                Key::Character(text) if text == "b" => state.move_word_back(grid),
                Key::Character(text) if text == "0" => state.move_line_start(grid),
                Key::Character(text) if text == "$" => state.move_line_end(grid),
                Key::Character(text) if text == "g" => state.move_top(grid),
                Key::Character(text) if text == "G" => state.move_bottom(grid),
                _ => {
                    // When: key has no copy binding, keep its state without forwarding to the terminal.
                }
            }
            if should_copy {
                copied_text = copy_mode_selected_text(state, grid);
                should_exit = true;
            } else {
                // When: should_copy is false, follow the source copy cursor without changing another viewport.
                let current = pane.resolved_viewport(grid);
                let next = GpuRenderer::copy_mode_view_top_after_move_legacy(state, grid, current);
                if next != current {
                    // Only a real move repins, so a suspended primary pin survives copy mode.
                    let at = super::viewport_anchor::ViewportBaseline::of(grid);
                    pane.viewport_anchor.set(&mut pane.viewport_top_abs, next, at);
                }
            }
        }
        drop(guard);
        // Cursor-only copy navigation can repin the viewport without editing the selection.
        if pane.display_view().is_none_or(|view| view.key() != pane.display_key()) {
            pane.adopt_display_view();
        }
        let next_range = if should_exit {
            // An exit withdraws the range before any clipboard callback can restore it.
            None
        } else {
            // When: should_exit is false, cursor-only navigation and clamped moves keep the same range.
            state.selected_range()
        };
        if previous_range != next_range {
            window.bump_selection_epoch();
        }
        if !should_exit {
            // When: should_exit is false, copy mode keeps the moved cursor and its ownership.
            return;
        }
        // Escape and empty yanks also exit. Only a pending copy can return the state.
        let kept_for_copy = window.copy_mode.take();
        if let Some(text) = copied_text {
            // When: copied_text is Some, parser and window borrows have ended before the shared
            // clipboard boundary; the result is noted once the clipboard has answered.
            let _ = self.copy_text_then(text, move |app, copied| {
                app.note_copy_result(win_id, copied);
                // A refused copy returns copy mode and its selection; a written one leaves it.
                let returned = (!copied).then_some(kept_for_copy).flatten();
                app.restore_copy_mode(win_id, active_pane, returned);
            });
        }
    }

    /// Return `state` to window `win_id`'s copy mode after its copy was refused, only while
    /// `pane_id` is still that window's active pane and no other copy mode has started there.
    fn restore_copy_mode(&mut self, win_id: WindowId, pane_id: u64, state: Option<CopyModeState>) {
        let Some(state) = state else {
            // When: no state was kept (copy mode had not exited), there is nothing to return.
            return;
        };
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: the window has closed, its copy mode is gone with it.
            return;
        };
        let active = window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane);
        if window.copy_mode.is_some() || active != Some(pane_id) {
            // When: `copy_mode` is set again or `active` is not `pane_id`, the kept cursor would
            // name the wrong owner or grid, so it is not returned.
            return;
        }
        // Input may have reached the PTY while the clipboard was deciding. Reclaim ownership.
        window.set_copy_mode(Some(state));
        window.request_window_redraw();
    }
}

pub(super) fn copy_mode_selected_text(state: &CopyModeState, grid: &Grid) -> Option<String> {
    let (start, end) = state.selected_range()?;
    let narrowed = grid.row_at_abs(start.1 as u64).and_then(|row| row.get(start.0));
    if start == end && !narrowed.is_some_and(|cell| cell.flags.contains(CellFlags::NARROWED)) {
        // When: start equals end, the range has no text, unless the cell is all of a wide character.
        return None;
    }
    let out = plain_text_from_grid_range(grid, (start.0, start.1 as u64), (end.0, end.1 as u64));
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
#[path = "window_keyboard_tests.rs"]
mod window_keyboard_tests;

#[cfg(test)]
#[path = "window_keyboard_copy_tests.rs"]
mod window_keyboard_copy_tests;

#[cfg(test)]
#[path = "window_keyboard_frames_tests.rs"]
mod window_keyboard_frames_tests;

#[path = "window_keyboard_ime.rs"]
mod ime;
pub(super) use ime::ime_route_for;
