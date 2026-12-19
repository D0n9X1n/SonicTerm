//! Terminal metadata paired with a single frozen viewport, independent of the parser lock.

use super::{HyperlinkId, MouseTracking, Osc7Cwd, Parser, SyncState};
use sonicterm_grid::{grid::GridView, hyperlink::Hyperlink};
use sonicterm_types::{ColorOverrides, CursorRequest};
use std::collections::{hash_map::Entry, HashMap};

/// Share identical display text with the frozen OSC 7 path without inferring either
/// a missing label or permission to use a display-only path for local operations.
enum DisplayCwd {
    Absent,
    Distinct(String),
    FrozenPath,
}

/// Immutable display state for one pane. Only OSC 8 targets used by displayed cells are retained.
pub struct TerminalFacts {
    colors: Option<Box<ColorOverrides>>,
    cursor_request: Option<CursorRequest>,
    cursor_visible: bool,
    title: Option<String>,
    icon_title: Option<String>,
    cwd: DisplayCwd,
    osc7_cwd: Option<Osc7Cwd>,
    cwd_revision: u64,
    mouse_tracking: MouseTracking,
    bracketed_paste: bool,
    sync: SyncState,
    links: HashMap<HyperlinkId, Hyperlink>,
}

impl Parser {
    /// Capture the parser facts for `view` immediately after freezing it under the same guard.
    /// No parser work may intervene: metadata-only sequences need not change the grid's revision.
    ///
    /// # Panics
    /// Panics if `view` cannot be identified as a current view of this parser's grid.
    #[must_use]
    pub fn display_facts(&self, view: &GridView) -> TerminalFacts {
        // A registry ID is local to its parser. Never resolve an old or foreign cell against it.
        assert!(view.matches_grid(self.grid()), "display view does not match the parser grid");
        let mut links = HashMap::new();
        let registry = self.hyperlinks();
        if !registry.is_empty() {
            // Only displayed cells need targets. Avoid scanning unrelated history or the saved screen.
            for slot in 0..view.rows() {
                let row =
                    view.row_at_abs(view.view_top_abs() + u64::from(slot)).expect("displayed row");
                for id in row.iter().filter_map(|cell| cell.hyperlink()) {
                    if let Entry::Vacant(entry) = links.entry(id) {
                        // Resolve each live target once, even when many cells share its ID.
                        if let Some(link) = registry.lookup(id) {
                            // The view must retain both strings after the registry reclaims the entry.
                            entry.insert(link.clone());
                        }
                    }
                }
            }
        }
        let osc7_cwd = self.osc7_cwd().cloned();
        let cwd = match (self.cwd(), &osc7_cwd) {
            (None, _) => DisplayCwd::Absent,
            (Some(text), Some(snapshot)) if text == snapshot.path.as_str() => {
                DisplayCwd::FrozenPath
            }
            (Some(text), _) => DisplayCwd::Distinct(text.to_owned()),
        };
        TerminalFacts {
            colors: self.color_overrides().cloned().map(Box::new),
            cursor_request: self.cursor_request(),
            cursor_visible: self.performer.cursor_visible,
            title: self.title().map(str::to_owned),
            icon_title: self.icon_title().map(str::to_owned),
            cwd,
            osc7_cwd,
            cwd_revision: self.cwd_revision(),
            mouse_tracking: self.mouse_tracking(),
            bracketed_paste: self.bracketed_paste_enabled(),
            sync: self.synchronized_output(),
            links,
        }
    }
}

impl TerminalFacts {
    /// Program colors layered over the pane's theme, if any.
    pub fn color_overrides(&self) -> Option<&ColorOverrides> {
        self.colors.as_deref()
    }

    /// Cursor shape and steadiness requested by the program.
    pub fn cursor_request(&self) -> Option<CursorRequest> {
        self.cursor_request
    }

    /// Program cursor visibility, before viewport and UI suppression.
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// Window title supplied by the program.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Icon title supplied by the program for the tab label.
    pub fn icon_title(&self) -> Option<&str> {
        self.icon_title.as_deref()
    }

    /// Display-only directory for tab labels, not authority for opening a local path.
    pub fn cwd(&self) -> Option<&str> {
        match &self.cwd {
            DisplayCwd::Absent => None,
            DisplayCwd::Distinct(text) => Some(text),
            DisplayCwd::FrozenPath => self.osc7_cwd().map(|snapshot| snapshot.path.as_str()),
        }
    }

    /// Working directory with the host and path provenance needed for local path checks.
    pub fn osc7_cwd(&self) -> Option<&Osc7Cwd> {
        self.osc7_cwd.as_ref()
    }

    /// Identity of the latest directory report, including revocation.
    pub fn cwd_revision(&self) -> u64 {
        self.cwd_revision
    }

    /// Mouse capture requested by the program.
    pub fn mouse_tracking(&self) -> MouseTracking {
        self.mouse_tracking
    }

    /// Whether the pane has enabled bracketed paste.
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.bracketed_paste
    }

    /// Synchronized output mode, epoch and reset count at admission.
    pub fn synchronized_output(&self) -> SyncState {
        self.sync
    }

    /// Metadata of an OSC 8 link from this viewport, never an offscreen or merely open link.
    pub fn hyperlink(&self, id: HyperlinkId) -> Option<&Hyperlink> {
        self.links.get(&id)
    }
}

#[cfg(test)]
#[path = "vt_display_tests.rs"]
mod vt_display_tests;
