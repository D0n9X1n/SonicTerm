use sonicterm_cfg::keymap::Action;
use sonicterm_ui::command_palette::CommandPaletteMode;
use winit::{event::KeyEvent, keyboard::ModifiersState};

use super::tab_edit::theme_tab_color_choices;
use crate::app::App;

impl App {
    fn command_palette_field_command(
        &self,
        logical_key: &winit::keyboard::Key,
    ) -> Option<crate::app::field_input::FieldCommand> {
        crate::app::field_input::field_command_for_key(
            logical_key,
            self.command_palette_modifiers(),
        )
    }

    fn command_palette_modifiers(&self) -> ModifiersState {
        match self.interaction.palette_attached_window {
            Some(id) => self.registry.windows.get(&id).map(|window| window.modifiers),
            None => self.main().map(|window| window.modifiers),
        }
        .unwrap_or_else(ModifiersState::empty)
    }

    fn command_palette_input_text(
        &mut self,
        logical_key: &winit::keyboard::Key,
        event_text: Option<Option<&str>>,
    ) {
        use winit::keyboard::{Key, NamedKey};
        let text = match event_text {
            Some(text) => text,
            None => match logical_key {
                Key::Character(text) => Some(text.as_str()),
                Key::Named(NamedKey::Space) => Some(" "),
                _ => None,
            },
        };
        // One whole-event replacement: RenameWindow validates atomically, other modes strip controls.
        self.interaction.command_palette.input_str(text.unwrap_or_default());
    }

    pub(in crate::app) fn command_palette_handle_key(&mut self, event: &KeyEvent) -> bool {
        let mods = self.command_palette_modifiers();
        if self.interaction.command_palette.is_open() && !self.palette_ime_is_composing() {
            // When: command_palette is open and palette_ime_is_composing is false, a clipboard chord belongs to its field.
            if let crate::app::field_input::FieldBinding::Clipboard { chord, action } =
                crate::app::field_input::first_field_binding(&self.keymap, event, mods)
            {
                // When: first_field_binding returns FieldBinding::Clipboard, the palette field owns chord and action before text input.
                if crate::app::keymap_dispatch::terminal_input_passthrough_binding(&chord, &action)
                {
                    // When: terminal_input_passthrough_binding accepts chord, the field consumes Alt+V without paste or text.
                    return true;
                }
                if let Some(owner) =
                    self.interaction.palette_attached_window.or(self.registry.main_window_id)
                {
                    // Rejected, empty, or unavailable clipboard text still belongs to the field, never a PTY.
                    self.run_field_clipboard_action(&action, owner);
                }
                return true;
            }
        }
        let text = super::text_edit::printable_event_text(event, mods);
        // Native events map through the unmodified layout key, as search does, because
        // Windows can report a Control chord's logical key as Unidentified.
        let command = crate::app::field_input::field_command_for_event(event, mods);
        self.command_palette_handle_input(&event.logical_key, Some(text), Some(command))
    }

    pub(in crate::app) fn command_palette_handle_logical_key(
        &mut self,
        logical_key: &winit::keyboard::Key,
    ) -> bool {
        self.command_palette_handle_input(logical_key, None, None)
    }

    fn command_palette_handle_input(
        &mut self,
        logical_key: &winit::keyboard::Key,
        event_text: Option<Option<&str>>,
        native_command: Option<Option<crate::app::field_input::FieldCommand>>,
    ) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if !self.interaction.command_palette.is_open() {
            // When: command_palette is closed no palette state may change here;
            // both callers gate on their own checks and discard this false.
            return false;
        }
        self.interaction.palette_pointer_capture = None;
        self.refresh_command_palette_context();
        if self.palette_ime_is_composing() {
            // When: palette_ime_is_composing is true the IME owns the keystroke;
            // swallow every key so a half-formed CJK sequence cannot also navigate.
            if matches!(*logical_key, Key::Named(NamedKey::Escape)) {
                if let Some(window) = match self.interaction.palette_attached_window {
                    Some(id) => self.registry.windows.get_mut(&id),
                    None => self.main_mut(),
                } {
                    window.ime.cancel();
                }
                self.update_command_palette_ime_cursor_area();
                self.request_redraw_for_overlay(self.interaction.palette_attached_window);
            }
            return true;
        }
        if self.interaction.command_palette.mode() == CommandPaletteMode::Confirm {
            // When: `mode` is `Confirm`, only Apply or Cancel closes the page; text input is ignored.
            match logical_key {
                Key::Named(NamedKey::Escape) => self.close_confirm_page(false),
                Key::Named(NamedKey::Enter) => {
                    let palette = &self.interaction.command_palette;
                    let (apply, choice) = (palette.confirm_applies(), palette.confirm_choice());
                    self.close_confirm_page_choosing(apply, choice);
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.interaction.command_palette.move_selection_down();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.interaction.command_palette.move_selection_up();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                }
                _ => {
                    // When: `logical_key` is any other key, swallow it so it never reaches a terminal.
                }
            }
            return true;
        }
        if self.interaction.command_palette.mode() == CommandPaletteMode::Agents {
            // When: mode is Agents, Enter opens the confirm page for the highlighted row, Escape
            // closes, Up and Down skip info rows; other keys edit the filter query.
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    // When: logical_key is Escape, the page closes and no agent is touched.
                    self.finish_agents_page(None);
                    return true;
                }
                Key::Named(NamedKey::Enter) => {
                    // When: logical_key is Enter, the highlighted row opens its confirm page.
                    self.activate_agent_row();
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    // When: logical_key is ArrowDown, the highlight steps down and no row acts.
                    self.interaction.command_palette.move_selection_down();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    return true;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    // When: logical_key is ArrowUp, the highlight steps up and no row acts.
                    self.interaction.command_palette.move_selection_up();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    return true;
                }
                _ => {
                    // When: logical_key is any other key, it edits the filter query below.
                }
            }
        }
        if self.interaction.command_palette.mode() == CommandPaletteMode::StatusSegments {
            // When: mode is StatusSegments, Enter toggles and keeps the page open, Left and Right
            // move a shown segment, Up and Down skip headings; other keys edit the filter query.
            let direction = match logical_key {
                Key::Named(NamedKey::Escape) => {
                    // When: logical_key is Escape, the checklist closes and its window redraws.
                    self.request_checklist_redraw();
                    self.interaction.command_palette.close();
                    self.interaction.palette_attached_window = None;
                    return true;
                }
                Key::Named(NamedKey::Enter) => {
                    // When: logical_key is Enter, the highlighted row toggles and the page stays open.
                    self.activate_status_segment_row();
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    // When: logical_key is ArrowDown, the highlight steps down past any heading.
                    self.interaction.command_palette.move_selection_down();
                    self.request_checklist_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    // When: logical_key is ArrowUp, the highlight steps up past any heading.
                    self.interaction.command_palette.move_selection_up();
                    self.request_checklist_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    Some(sonicterm_cfg::status_overrides::MoveDirection::Left)
                }
                Key::Named(NamedKey::ArrowRight) => {
                    Some(sonicterm_cfg::status_overrides::MoveDirection::Right)
                }
                _ => None,
            };
            if direction.is_some_and(|direction| self.move_status_segment_row(direction)) {
                // When: move_status_segment_row moved a shown segment, the arrow does not also move the caret.
                return true;
            }
        }
        if self.interaction.command_palette.mode() == CommandPaletteMode::Picker {
            // When: mode is Picker, arrows preview the highlighted row, Enter keeps it and
            // Escape restores the font the picker opened with; other keys edit the filter.
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    // When: logical_key is Escape, the picker closes and its original value comes back.
                    self.close_picker(false);
                    return true;
                }
                Key::Named(NamedKey::Enter) => {
                    // When: logical_key is Enter, the highlighted row stays for the session.
                    self.close_picker(true);
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    // When: logical_key is ArrowDown, the next row applies live.
                    self.interaction.command_palette.move_selection_down();
                    self.preview_picker();
                    return true;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    // When: logical_key is ArrowUp, the previous row applies live.
                    self.interaction.command_palette.move_selection_up();
                    self.preview_picker();
                    return true;
                }
                _ => {
                    // When: logical_key is any other key, it edits the filter query below.
                }
            }
        }
        if self.interaction.command_palette.mode()
            == sonicterm_ui::command_palette::CommandPaletteMode::TabColor
        {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.interaction.command_palette.close();
                    self.interaction.palette_attached_window = None;
                    self.interaction.tab_edit_target = None;
                    true
                }
                Key::Named(NamedKey::Enter) => {
                    let source =
                        self.interaction.palette_attached_window.or(self.registry.main_window_id);
                    self.apply_selected_tab_color();
                    self.interaction.command_palette.close();
                    self.interaction.palette_attached_window = None;
                    // Repaint the host even when a closed or moved tab left nothing to change.
                    self.request_redraw_for_overlay(source);
                    true
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.interaction.command_palette.move_selection_down();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.interaction.command_palette.move_selection_up();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                _ => true,
            }
        } else if let Some(command) =
            native_command.unwrap_or_else(|| self.command_palette_field_command(logical_key))
        {
            // When: command_palette_field_command recognizes an edit, extension, or select-all, only the attached editor consumes it.
            use crate::app::field_input::FieldCommand;
            match command {
                FieldCommand::Edit(edit) => self.interaction.command_palette.apply_text_edit(edit),
                FieldCommand::Extend(edit) => {
                    self.interaction.command_palette.apply_text_edit_extending(edit)
                }
                FieldCommand::SelectAll => self.interaction.command_palette.select_all(),
            }
            self.update_command_palette_ime_cursor_area();
            self.request_redraw_for_overlay(self.interaction.palette_attached_window);
            true
        } else if matches!(
            self.interaction.command_palette.mode(),
            CommandPaletteMode::RenameTab | CommandPaletteMode::RenameWindow
        ) {
            // When: matches! selects RenameTab or RenameWindow, consume keys locally instead of dispatching terminal commands.
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    let source =
                        self.interaction.palette_attached_window.or(self.registry.main_window_id);
                    self.interaction.command_palette.close();
                    self.interaction.window_rename_target = None;
                    self.interaction.tab_edit_target = None;
                    self.interaction.palette_attached_window = None;
                    self.request_redraw_for_overlay(source);
                    true
                }
                Key::Named(NamedKey::Enter) => {
                    // When: Enter ends a name edit, window and tab names use stable targets
                    // rather than active-tab state.
                    if self.interaction.command_palette.mode() == CommandPaletteMode::RenameWindow {
                        // When: RenameWindow owns the editor, validation must finish before changing the native title.
                        self.submit_window_name();
                        return true;
                    }
                    let title = self.interaction.command_palette.query().trim().to_string();
                    let source =
                        self.interaction.palette_attached_window.or(self.registry.main_window_id);
                    self.interaction.command_palette.close();
                    self.interaction.palette_attached_window = None;
                    // A closed or moved tab keeps its name; the title never lands on another tab.
                    self.edit_captured_tab(|tabs, tab| tabs.set_custom_title(tab, title));
                    self.request_redraw_for_overlay(source);
                    true
                }
                Key::Named(NamedKey::Backspace)
                    if !self.command_palette_modifiers().intersects(
                        ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SUPER,
                    ) =>
                {
                    self.interaction.command_palette.backspace();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Space) | Key::Character(_) => {
                    self.command_palette_input_text(logical_key, event_text);
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    self.interaction.command_palette.move_cursor_left();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.interaction.command_palette.move_cursor_right();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Home) => {
                    self.interaction.command_palette.move_cursor_home();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::End) => {
                    self.interaction.command_palette.move_cursor_end();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Delete) => {
                    self.interaction.command_palette.delete_forward();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                _ => true,
            }
        } else {
            // When: mode is neither TabColor nor RenameTab the palette shows
            // the command list, where Enter runs the selected action.
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.interaction.command_palette.close();
                    self.interaction.palette_attached_window = None;
                    true
                }
                Key::Named(NamedKey::Enter) => {
                    // When: Enter arrives in list mode it runs the highlighted
                    // entry; RenameTab and UpdateTabColor re-enter sub-modes.
                    let Some(action) = self.interaction.command_palette.current().cloned() else {
                        // When: `current` is absent, keep a disabled or empty result visible without dispatch.
                        self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                        return true;
                    };
                    self.interaction.command_palette.note_run(&action);
                    let source_window =
                        self.interaction.palette_attached_window.or(self.registry.main_window_id);
                    let action = match action {
                        sonicterm_ui::command_palette::PaletteEntry::Command(action) => action,
                        sonicterm_ui::command_palette::PaletteEntry::About => {
                            // When: About is selected, close the palette and open or focus the About window.
                            self.interaction.command_palette.close();
                            self.interaction.palette_attached_window = None;
                            self.show_about();
                            self.request_redraw_for_overlay(source_window);
                            return true;
                        }
                        sonicterm_ui::command_palette::PaletteEntry::Tab { id, .. } => {
                            // When: `Tab` supplies `id`, resolve it in the captured source before closing the palette.
                            let target = source_window.and_then(|window_id| {
                                let window = self
                                    .registry
                                    .windows
                                    .get(&window_id)
                                    .filter(|window| !window.hidden)?;
                                window
                                    .tabs
                                    .tabs()
                                    .iter()
                                    .position(|tab| tab.id == id)
                                    .map(|index| (window_id, index))
                            });
                            let Some((window_id, index)) = target else {
                                // When: `target` vanished, never substitute another tab or window at the old position.
                                self.request_redraw_for_overlay(
                                    self.interaction.palette_attached_window,
                                );
                                return true;
                            };
                            self.interaction.command_palette.close();
                            self.interaction.palette_attached_window = None;
                            self.run_action_for_window(&Action::ActivateTab(index), window_id);
                            self.request_redraw_for_overlay(Some(window_id));
                            return true;
                        }
                    };
                    if action == Action::RenameWindow {
                        // When: action is RenameWindow, capture source_window before another focus event can redirect it.
                        if let Some(id) = source_window {
                            self.start_rename_window(id);
                        }
                        return true;
                    }
                    if matches!(action, sonicterm_cfg::keymap::Action::RenameTab) {
                        // When: matches finds RenameTab the palette stays open as
                        // a rename editor seeded with the active tab title.
                        let body = source_window
                            .and_then(|id| self.registry.windows.get(&id))
                            .and_then(|window| window.tabs.active_title_body())
                            .unwrap_or_default();
                        self.interaction.command_palette.start_rename_tab(body);
                        self.capture_tab_edit_target(source_window);
                        self.update_command_palette_ime_cursor_area();
                        self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                        return true;
                    }
                    if matches!(action, sonicterm_cfg::keymap::Action::UpdateTabColor) {
                        // When: matches finds UpdateTabColor the palette switches
                        // to the tab color picker instead of closing.
                        let title = source_window
                            .and_then(|id| self.registry.windows.get(&id))
                            .and_then(|window| window.tabs.active_title_body())
                            .unwrap_or_default();
                        let choices = theme_tab_color_choices(&self.theme);
                        self.interaction.command_palette.start_tab_color_picker(title, choices);
                        self.capture_tab_edit_target(source_window);
                        self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                        return true;
                    }
                    self.interaction.command_palette.close();
                    self.interaction.palette_attached_window = None;
                    if let Some(source_window) = source_window {
                        self.run_action_for_window(&action, source_window);
                    } else {
                        // When: `source_window` is absent, only target-free commands reach the existing dispatcher.
                        self.run_action(&action);
                    }
                    true
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.interaction.command_palette.move_selection_down();
                    true
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.interaction.command_palette.move_selection_up();
                    true
                }
                Key::Named(page @ (NamedKey::PageDown | NamedKey::PageUp)) => {
                    self.interaction.command_palette.step_page(*page == NamedKey::PageDown);
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Backspace)
                    if !self.command_palette_modifiers().intersects(
                        ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SUPER,
                    ) =>
                {
                    self.interaction.command_palette.backspace();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Space) | Key::Character(_) => {
                    self.command_palette_input_text(logical_key, event_text);
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    self.interaction.command_palette.move_cursor_left();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.interaction.command_palette.move_cursor_right();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Home) => {
                    self.interaction.command_palette.move_cursor_home();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::End) => {
                    self.interaction.command_palette.move_cursor_end();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                Key::Named(NamedKey::Delete) => {
                    self.interaction.command_palette.delete_forward();
                    self.update_command_palette_ime_cursor_area();
                    self.request_redraw_for_overlay(self.interaction.palette_attached_window);
                    true
                }
                _ => true, // swallow other keys while palette is open
            }
        }
    }
}

#[cfg(test)]
#[path = "palette_keys_tests.rs"]
mod palette_keys_tests;
