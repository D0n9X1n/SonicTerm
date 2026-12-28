//! Copying a selection as soon as it is made, and pasting the primary selection with the middle
//! mouse button.
//!
//! Linux has a primary selection: selecting writes it and the middle button pastes it, and the
//! clipboard is never touched. macOS and Windows have none, so there `copy_on_select` writes the
//! clipboard and the middle button does nothing here.

use sonicterm_types::UserPayload;
use winit::window::WindowId;

use super::osc52_stream::ClipTargets;
use super::{App, PointerGesture, PointerGestureOwner, PtyInputSource};

impl App {
    /// Whether this host has a primary selection apart from the clipboard.
    fn has_primary_selection(&self) -> bool {
        #[cfg(test)]
        if self.testing.test_primary_text.is_some() {
            // When: `test_primary_text` is installed, a test stands in for a Linux desktop.
            return true;
        }
        cfg!(target_os = "linux")
    }

    /// Copy the selection that `gesture`, the left-button gesture a release just ended, made in
    /// `win_id`, when `copy_on_select` is on.
    ///
    /// A plain click left no selection by now and a program's own drag is not ours, so neither
    /// writes anything. A blank selection has no text and never clears what was copied before. The
    /// selection stays highlighted on every screen.
    pub(super) fn copy_on_select(&mut self, win_id: WindowId, gesture: Option<PointerGesture>) {
        let made_here = gesture.is_some_and(|gesture| {
            gesture.owner == PointerGestureOwner::Local && gesture.anchor.is_some()
        });
        if !made_here
            || !self.config.terminal.copy_on_select
            || self.interaction.synthesizing_pointer
        {
            // When: no local press `made_here` a selection, `copy_on_select` is off, or an agent is
            // `synthesizing_pointer`, the clipboard is not touched.
            return;
        }
        let Some((text, _)) = self.selected_text_in(win_id).filter(|(text, _)| !text.is_empty())
        else {
            // When: no `text` is selected, an empty write would clear the clipboard.
            return;
        };
        if self.has_primary_selection() {
            // When: `has_primary_selection`, the clipboard keeps what the user copied explicitly.
            let _ =
                self.copy_text_to(text, ClipTargets { clipboard: false, primary: true }, |_, _| {});
            return;
        }
        let _ = self.copy_text_then(text, move |app, copied| app.note_copy_result(win_id, copied));
    }

    /// Paste the primary selection into the pane under `win_id`'s pointer, which takes the focus,
    /// and into its broadcast receivers when it is the broadcast source.
    pub(super) fn paste_primary_at_pointer(&mut self, win_id: WindowId) {
        if !self.has_primary_selection() || self.interaction.synthesizing_pointer {
            // When: the host lacks `has_primary_selection`, or `synthesizing_pointer` says an agent
            // clicked, the button does nothing.
            return;
        }
        let Some(window) = self.registry.windows.get(&win_id) else {
            // When: `win_id` has closed, there is no pane to paste into.
            return;
        };
        if window.mouse_down || window.secondary_press.is_some() {
            // When: `mouse_down` or a `secondary_press` holds the pointer, the first button owns it.
            return;
        }
        let (cursor_x, cursor_y) = (window.cursor_pos.0 as f32, window.cursor_pos.1 as f32);
        let hit = if self.registry.main_window_id == Some(win_id) {
            self.main_pane_cell_at(cursor_x, cursor_y)
        } else {
            // When: `win_id` is a torn-out window, it lays out its own panes.
            super::child_window_pointer::child_pane_cell_at(window, cursor_x, cursor_y)
        };
        let Some((pane_id, _, _)) = hit else {
            // When: `hit` is `None`, no pane is under the pointer to paste into.
            return;
        };
        if let Some(window) = self.registry.windows.get_mut(&win_id) {
            if let Some(change) = window.begin_pointer_pane_focus_change(pane_id) {
                window.finish_pointer_pane_focus_change(change);
            }
        }
        let Some(text) = self.read_primary_text().filter(|text| !text.is_empty()) else {
            // When: the primary selection holds no `text`, there is nothing to paste.
            return;
        };
        let payload = UserPayload::Text(text);
        let (destinations, refusals) =
            self.paste_payload_to_destinations(pane_id, &payload, PtyInputSource::Paste);
        self.show_paste_refusals(self.kind_for(win_id), destinations, &refusals);
    }

    /// Read the primary selection's text; `None` when it has none or the native read failed.
    fn read_primary_text(&mut self) -> Option<String> {
        #[cfg(test)]
        if let Some(text) = self.testing.test_primary_text.clone() {
            // When: `test_primary_text` is installed, the desktop's selection is never read.
            return Some(text);
        }
        #[cfg(target_os = "linux")]
        {
            use arboard::{GetExtLinux, LinuxClipboardKind};
            let clipboard = self.clipboard.as_mut()?;
            clipboard.get().clipboard(LinuxClipboardKind::Primary).text().ok()
        }
        #[cfg(not(target_os = "linux"))]
        None
    }
}

#[cfg(test)]
#[path = "selection_clipboard_tests.rs"]
mod selection_clipboard_tests;
