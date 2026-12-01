//! The About window's accessibility: its tree of report rows and its Copy button.

use super::*;

impl App {
    /// Send About window `window_id`'s tree while a reader is connected and its rows changed.
    pub(super) fn flush_about_accessibility(&mut self, window_id: WindowId) {
        let title = self
            .registry
            .windows
            .get(&window_id)
            .map(|window| window.custom_window_name.clone())
            .unwrap_or_default();
        let Some((rows, copy)) = self
            .reports
            .about
            .view
            .as_ref()
            .map(|view| (view.accessible.clone(), view.button_label.clone()))
        else {
            // When: view is None, About shows nothing yet, so there is no tree to send.
            return;
        };
        let Some(state) = self.accessibility.get_mut(&window_id).filter(|state| state.active)
        else {
            // When: no reader is connected (`active` is false), no tree is built.
            return;
        };
        let mut hasher = DefaultHasher::new();
        (&title, &rows, &copy).hash(&mut hasher);
        let hash = hasher.finish();
        if state.sent_hash == Some(hash) {
            // When: sent_hash matches, the reader already has these rows.
            return;
        }
        state.sent_hash = Some(hash);
        state.send(build_about_tree(&title, &rows, &copy));
    }

    /// Answer a request to About window `window_id`: a connection sends its tree on the next flush,
    /// and a press on Copy copies; its rows are text, so nothing else runs.
    pub(super) fn handle_about_accessibility_request(
        &mut self,
        window_id: WindowId,
        request: AccessibilityRequest,
    ) {
        match request {
            AccessibilityRequest::InitialTree | AccessibilityRequest::Deactivated => {
                // A reader connected or left: the next flush sends a full tree, or none.
                if let Some(state) = self.accessibility.get_mut(&window_id) {
                    state.active = request == AccessibilityRequest::InitialTree;
                    state.sent_hash = None;
                }
            }
            AccessibilityRequest::Click { node, .. } if node == ABOUT_COPY_NODE.0 => {
                // When: the press is on the Copy node, copy as the button does.
                let _ = self.copy_about();
            }
            AccessibilityRequest::Click { .. }
            | AccessibilityRequest::Focus { .. }
            | AccessibilityRequest::Other => {
                // When: the request names a row or another action, the rows are text and run nothing.
            }
        }
    }
}
