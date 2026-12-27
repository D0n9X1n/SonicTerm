use sonicterm_ui::command_palette::{
    CommandPaletteMode, PaletteEntry, StatusSegmentRowKind, ROW_HEIGHT,
};
use sonicterm_ui::overlays::PaletteLayout;
use winit::{
    event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    keyboard::{Key, NamedKey},
    window::WindowId,
};

use crate::app::App;

pub(in crate::app) struct PalettePointerCapture {
    window_id: WindowId,
    target: PalettePointerTarget,
}

pub(super) enum PalettePointerTarget {
    /// A command or tab row, by what it runs. A recent command has a second row in its own group,
    /// so `recent` tells which of the two was pressed.
    Entry {
        entry: PaletteEntry,
        recent: bool,
    },
    /// A status line checklist row, by what it does.
    StatusRow(StatusSegmentRowKind),
    /// A picker row, by the value it applies.
    PickerRow(String),
    /// An Agents page row, by what it acts on.
    AgentRow(sonicterm_ui::command_palette::AgentRowKind),
    /// A confirm page's Apply or Cancel row, by its index; the page's rows never move.
    ConfirmRow(usize),
    Outside,
}

enum PalettePointerHit {
    Row {
        index: usize,
        entry: PaletteEntry,
    },
    /// A status line checklist row at filtered `index`.
    StatusRow {
        index: usize,
        kind: StatusSegmentRowKind,
    },
    /// A picker row at filtered `index`.
    PickerRow {
        index: usize,
        value: String,
    },
    /// An Agents page row at filtered `index`.
    AgentRow {
        index: usize,
        kind: sonicterm_ui::command_palette::AgentRowKind,
    },
    /// A confirm page row at `index`: Apply, Cancel, or one of its text lines.
    ConfirmRow {
        index: usize,
    },
    Outside,
    Inside,
}

impl App {
    fn command_palette_pointer_hit(&mut self, window_id: WindowId) -> Option<PalettePointerHit> {
        let window = self.registry.windows.get(&window_id)?;
        let renderer = window.renderer.as_ref()?;
        let (width, height) = renderer.logical_size();
        let (pointer_x, pointer_y) = (window.cursor_pos.0 as f32, window.cursor_pos.1 as f32);
        let layout = PaletteLayout::compute(
            &mut self.interaction.command_palette,
            width,
            height,
            self.config.appearance.panel_padding,
            renderer.scale_factor(),
        )?;
        if !layout.border.contains(pointer_x, pointer_y) {
            // When: `layout.border` excludes the pointer, reserve an outside dismissal rather than a terminal click.
            return Some(PalettePointerHit::Outside);
        }
        if let Some(row) = layout.rows.iter().find(|row| row.rect.contains(pointer_x, pointer_y)) {
            // When: `row.rect` contains the pointer, retain its displayed identity before refreshing live targets.
            if self.interaction.command_palette.mode() == CommandPaletteMode::StatusSegments {
                // When: mode is StatusSegments, the row is named by what it does.
                let rows = self.interaction.command_palette.status_segment_rows();
                let kind = rows.get(row.item_index)?.kind;
                return Some(PalettePointerHit::StatusRow { index: row.item_index, kind });
            }
            if self.interaction.command_palette.mode() == CommandPaletteMode::Agents {
                // When: mode is Agents, the row is named by what it acts on.
                let rows = self.interaction.command_palette.agent_rows();
                let kind = rows.get(row.item_index)?.kind;
                return Some(PalettePointerHit::AgentRow { index: row.item_index, kind });
            }
            if self.interaction.command_palette.mode() == CommandPaletteMode::Confirm {
                // When: mode is Confirm, the row is named by its index; only Apply and Cancel press.
                self.interaction.command_palette.confirm_rows().get(row.item_index)?;
                return Some(PalettePointerHit::ConfirmRow { index: row.item_index });
            }
            if self.interaction.command_palette.mode() == CommandPaletteMode::Picker {
                // When: mode is Picker, the row is named by the value it applies.
                let rows = self.interaction.command_palette.picker_rows();
                let value = rows.get(row.item_index)?.value.clone();
                return Some(PalettePointerHit::PickerRow { index: row.item_index, value });
            }
            let entry =
                self.interaction.command_palette.visible().get(row.item_index).copied()?.clone();
            return Some(PalettePointerHit::Row { index: row.item_index, entry });
        }
        Some(PalettePointerHit::Inside)
    }

    /// Capture the row under a left press so the release can act on it, highlighting it now.
    fn press_command_palette_pointer(
        &mut self,
        window_id: WindowId,
        hit: Option<PalettePointerHit>,
    ) {
        // A press highlights its row where it is; a row cut by the list's edge must not scroll away
        // from the pointer before the release.
        let palette = &mut self.interaction.command_palette;
        self.interaction.palette_pointer_capture = match hit {
            Some(PalettePointerHit::Row { index, entry }) => {
                // Capture the displayed identity before any live target refresh can move this row.
                let recent = palette.is_recent_row(index);
                palette.select_in_place(|palette| palette.select_visible_index(index));
                Some(PalettePointerCapture {
                    window_id,
                    target: PalettePointerTarget::Entry { entry, recent },
                })
            }
            Some(PalettePointerHit::PickerRow { index, value }) => {
                // A picker row is highlighted on press and applied on release.
                palette.select_in_place(|palette| palette.select_picker_row(index)).then_some(
                    PalettePointerCapture {
                        window_id,
                        target: PalettePointerTarget::PickerRow(value),
                    },
                )
            }
            Some(PalettePointerHit::AgentRow { index, kind }) => {
                // An info row cannot be pressed; a row is highlighted on press.
                palette.select_in_place(|palette| palette.select_agent_row(index)).then_some(
                    PalettePointerCapture {
                        window_id,
                        target: PalettePointerTarget::AgentRow(kind),
                    },
                )
            }
            Some(PalettePointerHit::ConfirmRow { index }) => {
                // Only Apply and Cancel can be pressed; a text line is not a button.
                palette.select_in_place(|palette| palette.select_confirm_row(index)).then_some(
                    PalettePointerCapture {
                        window_id,
                        target: PalettePointerTarget::ConfirmRow(index),
                    },
                )
            }
            Some(PalettePointerHit::StatusRow { index, kind }) => {
                // A heading cannot be pressed; a row is highlighted on press.
                palette.select_in_place(|palette| palette.select_status_row(index)).then_some(
                    PalettePointerCapture {
                        window_id,
                        target: PalettePointerTarget::StatusRow(kind),
                    },
                )
            }
            Some(PalettePointerHit::Outside) => {
                Some(PalettePointerCapture { window_id, target: PalettePointerTarget::Outside })
            }
            _ => None,
        };
        self.request_redraw_for_overlay(Some(window_id));
    }

    /// A left click on confirm page row `index`, through the same press and release a pointer
    /// takes; headless tests have no renderer to hit-test against.
    #[cfg(test)]
    pub(in crate::app) fn click_confirm_row(&mut self, window_id: WindowId, index: usize) {
        self.press_command_palette_pointer(
            window_id,
            Some(PalettePointerHit::ConfirmRow { index }),
        );
        self.release_command_palette_pointer(
            window_id,
            Some(PalettePointerHit::ConfirmRow { index }),
        );
    }

    fn release_command_palette_pointer(
        &mut self,
        window_id: WindowId,
        hit: Option<PalettePointerHit>,
    ) {
        let Some(capture) = self.interaction.palette_pointer_capture.take() else {
            // When: `palette_pointer_capture` is empty, swallow the opener's release without choosing a row.
            return;
        };
        if capture.window_id != window_id
            || self.interaction.palette_attached_window.or(self.registry.main_window_id)
                != Some(window_id)
            || !self.interaction.command_palette.is_open()
            || !matches!(
                self.interaction.command_palette.mode(),
                CommandPaletteMode::Commands
                    | CommandPaletteMode::StatusSegments
                    | CommandPaletteMode::Picker
                    | CommandPaletteMode::Agents
                    | CommandPaletteMode::Confirm
            )
            || self.palette_ime_is_composing()
        {
            // When: `capture` no longer belongs to this open command input, cancel rather than execute across context changes.
            return;
        }
        match (capture.target, hit) {
            (PalettePointerTarget::Outside, Some(PalettePointerHit::Outside))
                if self.interaction.command_palette.mode() == CommandPaletteMode::Picker =>
            {
                // An outside click cancels the picker and restores the value it opened with.
                self.close_picker(false);
            }
            (PalettePointerTarget::Outside, Some(PalettePointerHit::Outside))
                if self.interaction.command_palette.mode() == CommandPaletteMode::Confirm =>
            {
                // An outside click cancels the confirm page as Escape does, so its pending action
                // is dropped with it.
                self.close_confirm_page(false);
            }
            (PalettePointerTarget::Outside, Some(PalettePointerHit::Outside)) => {
                self.interaction.command_palette.close();
                self.interaction.palette_attached_window = None;
                self.request_redraw_for_overlay(Some(window_id));
            }
            (
                PalettePointerTarget::Entry { entry: pressed, recent },
                Some(PalettePointerHit::Row { index, entry }),
            ) if pressed.same_identity(&entry)
                && self.interaction.command_palette.is_recent_row(index) == recent =>
            {
                // Revalidate live context before delegating the displayed identity to the Enter route.
                self.refresh_command_palette_context();
                if self
                    .interaction
                    .command_palette
                    .current()
                    .is_some_and(|entry| pressed.same_identity(entry))
                {
                    self.command_palette_handle_logical_key(&Key::Named(NamedKey::Enter));
                }
                self.request_redraw_for_overlay(Some(window_id));
            }
            (
                PalettePointerTarget::StatusRow(pressed),
                Some(PalettePointerHit::StatusRow { index, kind }),
            ) if pressed == kind => {
                // The checklist row released on is the one pressed: toggle it and keep the page.
                if self.interaction.command_palette.select_status_row(index) {
                    self.activate_status_segment_row();
                }
                // The checklist's window is `window_id` here; an activation already asked once.
                self.request_checklist_redraw();
            }
            (
                PalettePointerTarget::AgentRow(pressed),
                Some(PalettePointerHit::AgentRow { index, kind }),
            ) if pressed == kind && self.interaction.command_palette.select_agent_row(index) => {
                // The row released on is the one pressed: open its confirm page, as Enter does; a
                // click never disconnects on its own.
                self.activate_agent_row();
            }
            (
                PalettePointerTarget::ConfirmRow(pressed),
                Some(PalettePointerHit::ConfirmRow { index }),
            ) if pressed == index && self.interaction.command_palette.select_confirm_row(index) => {
                // The row released on is the one pressed: act as Enter on it.
                let palette = &self.interaction.command_palette;
                let (apply, choice) = (palette.confirm_applies(), palette.confirm_choice());
                self.close_confirm_page_choosing(apply, choice);
            }
            (
                PalettePointerTarget::PickerRow(pressed),
                Some(PalettePointerHit::PickerRow { index, value }),
            ) if pressed == value && self.interaction.command_palette.select_picker_row(index) => {
                // The picker row released on is the one pressed: keep that value and close.
                self.close_picker(true);
            }
            _ => {
                // When: `hit` no longer names `capture.target`, leave the modal open without dispatch.
            }
        }
    }

    /// Consume attached-modal pointer input without stealing a previously latched terminal or chrome gesture.
    pub(in crate::app) fn command_palette_handle_pointer_event(
        &mut self,
        window_id: WindowId,
        event: &WindowEvent,
    ) -> bool {
        if !self.interaction.command_palette.is_open() {
            // When: `command_palette` is closed, revoke any capture and leave terminal event ownership unchanged.
            self.interaction.palette_pointer_capture = None;
            return false;
        }
        if self.interaction.palette_attached_window.or(self.registry.main_window_id)
            != Some(window_id)
        {
            // When: `window_id` differs from the palette host, leave that window's pointer input independent.
            return false;
        }
        if matches!(
            event,
            WindowEvent::Focused(false)
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::Resized(_)
                | WindowEvent::ScaleFactorChanged { .. }
                | WindowEvent::CloseRequested
                | WindowEvent::Destroyed
        ) {
            // When: `matches!` identifies input or lifecycle changes, revoke the click while preserving normal event handling.
            self.interaction.palette_pointer_capture = None;
            return false;
        }
        let Some(window) =
            self.registry.windows.get_mut(&window_id).filter(|window| !window.hidden)
        else {
            // When: `window_id` has no visible host, its stale capture cannot borrow another window's context.
            self.interaction.palette_pointer_capture = None;
            return false;
        };
        if window.mouse_down
            || window.pointer_gesture.is_some()
            || window.pressed_tab.is_some()
            || window.drag_session.is_some()
            || window.scrollbar_drag.is_some()
            || window.splitter_drag.is_some()
        {
            // When: `window` already owns a held gesture, its original handler must receive motion and the paired release.
            self.interaction.palette_pointer_capture = None;
            return false;
        }
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                window.cursor_pos = (position.x, position.y);
                // The open palette owns this window's cursor at the turn's cursor sync.
                window.invalidate_path_hover();
                true
            }
            WindowEvent::CursorLeft { .. } => {
                window.cursor_pos = (-1.0, -1.0);
                window.invalidate_path_hover();
                self.interaction.palette_pointer_capture = None;
                true
            }
            WindowEvent::CursorEntered { .. } => true,
            WindowEvent::MouseInput { state, button, .. } => {
                // When: `MouseInput` belongs to the modal, never forward either half of the click to a terminal.
                if !matches!(
                    self.interaction.command_palette.mode(),
                    CommandPaletteMode::Commands
                        | CommandPaletteMode::StatusSegments
                        | CommandPaletteMode::Picker
                        | CommandPaletteMode::Agents
                        | CommandPaletteMode::Confirm
                ) || self.palette_ime_is_composing()
                    || *button != MouseButton::Left
                {
                    // When: `button`, mode, or composition forbids activation, consume input without retaining a click.
                    self.interaction.palette_pointer_capture = None;
                    return true;
                }
                let hit = self.command_palette_pointer_hit(window_id);
                match state {
                    ElementState::Pressed => self.press_command_palette_pointer(window_id, hit),
                    ElementState::Released => self.release_command_palette_pointer(window_id, hit),
                }
                true
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                // When: `MouseWheel` belongs to the modal, cancel held clicks and keep all deltas away from the PTY.
                let scale =
                    window.renderer.as_ref().map_or(1.0, |renderer| renderer.scale_factor());
                let row_px = ROW_HEIGHT as f64 * f64::from(scale);
                self.interaction.palette_pointer_capture = None;
                if self.interaction.command_palette.mode() != CommandPaletteMode::Commands
                    || self.palette_ime_is_composing()
                {
                    // When: `command_palette` is editing a title/color or composing, wheel input cannot change its selection.
                    return true;
                }
                if *phase == TouchPhase::Started {
                    // Fingers touched the trackpad again: travel left from before is not theirs.
                    self.interaction.command_palette.end_wheel_travel();
                }
                self.refresh_command_palette_context();
                // The layout pass publishes the visible height the highlight must stay in.
                let _ = self.command_palette_pointer_hit(window_id);
                let palette = &mut self.interaction.command_palette;
                let rows = match delta {
                    MouseScrollDelta::LineDelta(_, lines) if lines.is_finite() && *lines != 0.0 => {
                        // One notch is one row, whatever count the wheel reports for it.
                        palette.end_wheel_travel();
                        -(lines.signum() as isize)
                    }
                    MouseScrollDelta::LineDelta(..) => 0,
                    MouseScrollDelta::PixelDelta(position) => {
                        palette.wheel_travel(position.y / row_px)
                    }
                };
                if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    palette.end_wheel_travel();
                }
                if palette.step_selection(rows) {
                    self.request_redraw_for_overlay(Some(window_id));
                }
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "palette_pointer_tests.rs"]
mod palette_pointer_tests;
