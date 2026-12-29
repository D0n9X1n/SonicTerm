//! Source-window IME routing and commit handling.

use super::*;
use crate::app::FrontmostKind;
use sonicterm_io::Bytes;

impl App {
    /// Where an IME commit in `win_id` goes now, or `None` when the window is gone. The handler and
    /// the status line's `ime` segment both read this, so they cannot name different owners.
    pub(in crate::app) fn ime_route(&self, win_id: WindowId) -> Option<ImeRoute> {
        let window = self.registry.windows.get(&win_id)?;
        Some(ime_route_for(window, self.command_palette_owns_input(win_id)))
    }

    /// Route composition through the source window's palette, search, READONLY, or terminal owner.
    pub(in crate::app) fn handle_window_ime(&mut self, win_id: WindowId, ime_event: Ime) {
        if self.status_focus_ime(win_id, &ime_event) {
            // When: `status_focus_ime` consumed it, the strip owns focus and no composition reaches a pane.
            return;
        }
        let Some(route) = self.ime_route(win_id) else {
            // When: ime_route is None, win_id no longer resolves; a late event must not reach another window.
            return;
        };
        if route == ImeRoute::Palette
            && self.command_palette_handle_ime_in_window(win_id, &ime_event)
        {
            // When: route is Palette and the palette consumed ime_event, no other input owner may receive it.
            return;
        }
        let Some(window) = self.registry.windows.get_mut(&win_id) else {
            // When: win_id no longer resolves, a late IME event must not fall back to another window.
            return;
        };
        // A palette that declined the event leaves the remaining owners in their usual order.
        let route = ime_route_for(window, false);
        let showed_preedit = window.ime.has_visible_preedit();
        let committed = match ime_event {
            Ime::Enabled => {
                window.ime.handle_enabled();
                String::new()
            }
            Ime::Disabled => {
                window.ime.handle_disabled();
                String::new()
            }
            Ime::Preedit(text, cursor) => {
                window.ime.handle_preedit(&text, cursor);
                if window.ime.is_composing() {
                    // An empty preedit alone does not transfer keyboard ownership.
                    window.redraw.priority.invalidate();
                }
                String::new()
            }
            Ime::Commit(text) => {
                window.ime.handle_commit(&text);
                window.ime.take_commits()
            }
        };
        let active_pane =
            window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane);
        // Over a pane only a preedit is drawn: committed text waits for its echo, which asks for its
        // own frame, and input methods send an empty preedit before each commit. A frame for either
        // would repeat the picture on screen and, under software pacing, delay the echo.
        let redraws = route != ImeRoute::Pane || showed_preedit || window.ime.has_visible_preedit();
        if redraws {
            self.request_redraw_once(win_id);
        }
        if committed.is_empty() {
            // When: committed is empty, a composition change has no search or PTY input.
            return;
        }
        match route {
            // An open search owns the commit even when its pane is temporarily missing.
            ImeRoute::Search => {
                self.search_handle_ime_commit(win_id, &committed);
            }
            ImeRoute::CopyMode => {
                // Copy mode owns the keyboard, so the commit is dropped; the status line says so.
                if let Some(window) = self.registry.windows.get_mut(&win_id) {
                    window.ime_discarded_at = Some(std::time::Instant::now());
                }
            }
            ImeRoute::Pane | ImeRoute::Palette => {
                if let Some(active_pane) = active_pane {
                    self.type_text(win_id, active_pane, committed);
                }
            }
        }
    }

    /// Type `text` into `active_pane` of `win_id`, and into its broadcast receivers when it is the
    /// broadcast source.
    fn type_text(&mut self, win_id: WindowId, active_pane: u64, text: String) {
        let bytes = Bytes::from(text.into_bytes());
        self.write_source_input(win_id, active_pane, bytes.clone(), None);
        self.broadcast_from(active_pane, bytes, PtyInputSource::Ime);
    }

    /// Send a binding's `text` where typed text goes in the window `kind` names: its open search
    /// field, else its active pane. READONLY and copy mode send nothing.
    pub(in crate::app) fn send_text_for_kind(&mut self, kind: FrontmostKind, text: &str) {
        let win_id = match kind {
            FrontmostKind::Child(id) => Some(id),
            _ => self.registry.main_window_id,
        };
        let Some((win_id, route)) = win_id.and_then(|id| Some((id, self.ime_route(id)?))) else {
            // When: win_id has no live window, there is nothing to type into.
            return;
        };
        match route {
            ImeRoute::Search => {
                self.search_handle_ime_commit(win_id, text);
            }
            ImeRoute::CopyMode => {
                // When: route is CopyMode, that mode owns the keyboard and no typed text reaches the pane.
            }
            ImeRoute::Pane | ImeRoute::Palette => {
                let pane = self.active_pane_id_for_kind(kind);
                if let Some(pane_id) = pane.filter(|id| self.admits_new_user_input(*id)) {
                    self.type_text(win_id, pane_id, text.to_owned());
                }
            }
        }
    }
}

/// The route for `window`; `palette_owns_input` says the command palette owns this window's input.
pub(in crate::app) fn ime_route_for(
    window: &super::super::window_state::WindowState,
    palette_owns_input: bool,
) -> ImeRoute {
    let search_open =
        window.tab_states.get(window.tabs.active_index()).is_some_and(|tab| tab.search.is_some());
    if palette_owns_input {
        ImeRoute::Palette
    } else if search_open {
        // When: search_open, an open search owns the commit before copy mode or the pane.
        ImeRoute::Search
    } else if window.copy_mode.is_some() {
        // When: copy_mode is active, it owns the keyboard and the commit is dropped.
        ImeRoute::CopyMode
    } else {
        // When: palette_owns_input, search_open and copy_mode are all off, the pane receives it.
        ImeRoute::Pane
    }
}

#[cfg(test)]
#[path = "window_keyboard_ime_tests.rs"]
mod window_keyboard_ime_tests;
