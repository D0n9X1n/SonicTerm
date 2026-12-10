use std::collections::HashMap;

use sonicterm_types::{OwnerKind, ResourceOwnerId};
use sonicterm_ui::{
    pane::PaneTree,
    search::SearchState,
    tabs::{CommandStatus, Tab},
};
use sonicterm_vt::vt::Parser;
use winit::window::WindowId;

use super::{privilege::cached_foreground_privileged, App, OwnerGuard, PaneState, TransferError};

/// Refused attachment retaining the live tab and every pane for source restoration.
#[doc(hidden)]
pub struct TabAttachmentError {
    /// The destination or accounting boundary that refused the transfer.
    pub error: TransferError,
    /// Tab that remains owned by the caller.
    pub tab: Tab,
    /// Unchanged pane tree, focus, zoom, and tab-local state.
    pub state: TabState,
    /// Live panes, PTYs, and original charges retained on refusal.
    pub panes: super::DetachedPanes,
}

impl std::fmt::Debug for TabAttachmentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TabAttachmentError")
            .field("error", &self.error)
            .field("tab", &self.tab.id)
            .finish()
    }
}

impl App {
    /// Detach a main-window tab and return custody of its live pane graph.
    pub fn detach_tab_state(
        &mut self,
        index: usize,
    ) -> Option<(Tab, TabState, super::DetachedPanes)> {
        self.detach_from_child(self.registry.main_window_id?, index)
    }

    /// Attach and activate a main-window tab, returning all live state if it cannot be admitted.
    pub fn attach_tab_state(
        &mut self,
        index: usize,
        tab: Tab,
        state: TabState,
        panes: super::DetachedPanes,
    ) -> Result<(), Box<TabAttachmentError>> {
        let Some(target) = self.registry.main_window_id else {
            // When: main_window_id is absent, return custody instead of dropping the caller's PTYs.
            return Err(Box::new(TabAttachmentError {
                error: TransferError::TargetMissing,
                tab,
                state,
                panes,
            }));
        };
        self.attach_to_window(target, index, tab, state, panes)
    }

    /// Detach one window's tab without closing its panes or changing their attribution.
    pub fn detach_from_child(
        &mut self,
        source: WindowId,
        index: usize,
    ) -> Option<(Tab, TabState, super::DetachedPanes)> {
        let window = self.registry.windows.get_mut(&source)?;
        let tab = window.tabs.tabs().get(index)?.clone();
        let state = window.tab_states.get(index)?;
        let leaves = state.tree.leaves();
        if !leaves.iter().all(|id| window.panes.contains_key(id)) {
            // When: leaves names an id absent from window.panes, refuse before detaching a partial tab.
            return None;
        }
        let mut panes = super::DetachedPanes::default();
        let state = window.tab_states.remove(index);
        // Every later tab moved up one position.
        window.revoke_tab_positions(index..);
        window.tabs.close(tab.id);
        for id in leaves {
            panes.push(window.remove_pane(id).expect("validated live leaf"));
        }
        Some((tab, state, panes))
    }

    /// Attach to an existing child while retaining custody on any destination or accounting refusal.
    pub fn attach_to_child(
        &mut self,
        target: WindowId,
        index: usize,
        tab: Tab,
        state: TabState,
        panes: super::DetachedPanes,
    ) -> Result<(), Box<TabAttachmentError>> {
        self.attach_to_window(target, index, tab, state, panes)
    }

    pub(super) fn validate_transfer_destination(
        &self,
        target: WindowId,
    ) -> Result<(), TransferError> {
        let window = self.registry.windows.get(&target).ok_or(TransferError::TargetMissing)?;
        let test_geometry = window.test_pane_viewport.is_some()
            || (self.registry.main_window_id == Some(target)
                && self.testing.test_viewport_override.is_some());
        if window.renderer.is_none() && !test_geometry {
            // When: `window.renderer` and explicit test geometry are absent, retain the source instead of inventing a destination size.
            return Err(TransferError::TargetNotReady);
        }
        Ok(())
    }

    pub(super) fn transfer_pane_owners(
        &self,
        panes: &mut super::DetachedPanes,
        target: Option<ResourceOwnerId>,
    ) -> Result<(), TransferError> {
        let Some(target) = target else {
            // When: the target is explicitly unregistered, only uncharged panes can leave their source hierarchy.
            if panes.values().any(|pane| {
                pane.charges.values().any(|charge| !charge.committed_amount().is_zero())
            }) {
                // When: panes retain a nonzero committed_amount, an unregistered destination cannot preserve their attribution.
                return Err(TransferError::AccountingRefused);
            }
            for pane in panes.values_mut() {
                pane.charges.clear();
                drop(pane.owner.take());
            }
            return Ok(());
        };
        // Held ascending by id, so owners are created in a stable order.
        let ids: Vec<_> = panes.keys().copied().collect();
        let mut provisional = HashMap::with_capacity(ids.len());
        for id in ids {
            let pane = &panes[&id];
            if pane.owner.as_ref().is_some_and(|owner| {
                self.governor
                    .snapshot(owner.id())
                    .is_ok_and(|snapshot| snapshot.parent == Some(target))
            }) {
                // When: pane.owner already has parent target, retain its guard and charges without replacing their identities.
                continue;
            }
            let owner = self
                .governor
                .create_child(target, OwnerKind::AppPane, super::pane_owner_limits())
                .map_err(|error| {
                    tracing::warn!(
                        ?error,
                        pane_id = id,
                        "tab transfer could not create destination pane owner"
                    );
                    TransferError::AccountingRefused
                })?;
            provisional.insert(id, OwnerGuard::new(self.governor.clone(), owner));
        }
        let transfers = panes
            .iter_mut()
            .filter_map(|(id, pane)| provisional.get(&id).map(|owner| (pane, owner.id())))
            .flat_map(|(pane, owner)| pane.charges.values_mut().map(move |charge| (charge, owner)));
        sonicterm_resource::CommittedReservation::transfer_many(transfers).map_err(|error| {
            tracing::warn!(
                ?error,
                "tab transfer charge batch refused; source attribution retained"
            );
            TransferError::AccountingRefused
        })?;
        for (id, owner) in provisional {
            let pane = panes.get_mut(&id).expect("provisional owner has a live pane");
            drop(pane.owner.replace(owner));
        }
        Ok(())
    }

    fn attach_to_window(
        &mut self,
        target: WindowId,
        index: usize,
        tab: Tab,
        state: TabState,
        mut panes: super::DetachedPanes,
    ) -> Result<(), Box<TabAttachmentError>> {
        let prepare = (|| {
            self.validate_transfer_destination(target)?;
            let leaves = state.tree.leaves();
            if !leaves.contains(&state.active_pane)
                || state.tree.zoomed_pane_id().is_some_and(|id| id != state.active_pane)
                || leaves.len() != panes.len()
                || !leaves.iter().all(|id| panes.contains_key(id))
            {
                // When: active/visible identity or leaf custody disagrees, do not invent a pane or discard live state.
                return Err(TransferError::InvalidTopology);
            }
            let window = self.registry.windows.get_mut(&target).expect("validated destination");
            if window.tabs.tabs().iter().any(|existing| existing.id == tab.id)
                || panes.keys().any(|id| window.panes.contains_key(id))
            {
                // When: window.tabs or window.panes already contains a moved identity, insertion would replace unrelated live state.
                return Err(TransferError::InvalidTopology);
            }
            let index = index.min(window.tabs.len());
            let mut tabs = window.tabs.clone();
            tabs.insert(index, tab.clone());
            window.tab_states.reserve(1);
            window.panes.reserve(panes.len());
            let owner = window.owner.as_ref().map(OwnerGuard::id);
            self.transfer_pane_owners(&mut panes, owner)?;
            Ok((index, tabs))
        })();
        let (index, tabs) = match prepare {
            Ok(prepared) => prepared,
            Err(error) => {
                // When: prepare returns Err(error), every live pane and original charge stays in the returned custody.
                return Err(Box::new(TabAttachmentError { error, tab, state, panes }));
            }
        };
        let window =
            self.registry.windows.get_mut(&target).expect("synchronous prepared destination");
        for pane in panes.values() {
            *pane.redraw_target.lock() = Some(target);
        }
        let refused = window.panes.attach_set(panes);
        assert_eq!(refused.len(), 0, "the moved ids were checked absent above");
        window.tabs = tabs;
        window.tab_states.insert(index, state);
        // The inserted tab and every later one changed position.
        window.revoke_tab_positions(index..);
        if self.registry.main_window_id == Some(target) {
            self.resize_visible_panes();
        } else {
            // When: target is not main_window_id, complete geometry against the destination child's own renderer.
            super::child_window::resize_visible_panes_in_child(window);
        }
        Ok(())
    }
}

/// Compute the wezterm-style pretty tab title for the active pane and
/// (if it differs from the current `TabBar` active title) apply it via
/// `set_active_title`. Returns the title actually applied, or `None` if
/// no change was needed.
///
/// Refactored out of `app/window_event.rs` so the equivalent code path
/// in `app/child_window_redraw.rs` (Cmd+N / tear-out windows) can share the
/// same logic — otherwise child windows fall back to the literal
/// "shell N" placeholder set at spawn time.
///
/// The process name and warning come from the pane's cached foreground sample; the frame
/// sets demand separately, and the worker never runs here.
///
/// `pane_id` names `pane`; the tab records it as its label's source, which decides who may read
/// the label through MCP.
pub fn refresh_active_tab_title(
    tabs: &mut sonicterm_ui::tabs::TabBar,
    pane_id: u64,
    pane: &PaneState,
    parser: &Parser,
    tab_idx: usize,
) -> Option<String> {
    refresh_tab_title(tabs, tab_idx, pane_id, pane, parser)
}

/// Refresh the indexed tab from its own active pane without activating or measuring it.
pub(super) fn refresh_tab_title(
    tabs: &mut sonicterm_ui::tabs::TabBar,
    tab_idx: usize,
    pane_id: u64,
    pane: &PaneState,
    parser: &Parser,
) -> Option<String> {
    let cwd = parser.cwd().map(str::to_string);
    let raw_title = parser.title().map(str::to_string);
    tabs.set_foreground_privileged(tab_idx, cached_foreground_privileged(pane));
    let proc_name = pane
        .fg_proc_cache
        .as_ref()
        .and_then(|(_, process)| process.as_ref().map(|process| process.name.clone()));
    // A direct launch's program names the tab when nothing better is known: the body when there
    // is no OSC title and no folder, in place of `shell`, and the icon until a process is known.
    let auto_title = sonicterm_ui::tab_title::format_tab_title_launched(
        tab_idx,
        cwd.as_deref(),
        proc_name.as_deref(),
        raw_title.as_deref(),
        pane.launched_program.as_deref(),
    );
    // The active pane's OSC 1 name names the label only; a blank one names nothing.
    let icon_title = parser.icon_title().map(str::trim).filter(|name| !name.is_empty());
    let Some(tab) = tabs.tabs().get(tab_idx) else {
        // When: tab_idx addresses no tab, there is no label to refresh.
        return None;
    };
    if tab.auto_title == auto_title
        && tab.icon_title.as_deref() == icon_title
        && tab.label_source_pane == Some(pane_id)
    {
        // When: tab.auto_title, tab.icon_title and tab.label_source_pane already equal auto_title,
        // icon_title and pane_id, the label and caption show them and nothing is set.
        return None;
    }
    let shown = tab.title.clone();
    tabs.set_titles(tab_idx, auto_title, icon_title.map(str::to_string), pane_id);
    let title = tabs.tabs().get(tab_idx).map(|tab| tab.title.clone())?;
    (title != shown).then_some(title)
}

/// Per-tab state. The `TabBar` keeps title/order; this struct tracks the
/// pane tree and the focused leaf inside the tab.
pub struct TabState {
    /// The pane tree; changed only through its own methods, each of which draws a fresh layout
    /// revision.
    pub tree: super::tab_tree::TabTree,
    pub active_pane: u64,
    pub search: Option<SearchState>,
    /// Latest counted edit awaiting this tab's first presented result on the edited pane.
    pub(super) pending_search_edit: Option<(u64, std::time::Instant)>,
    pub command: CommandStatus,
}

impl TabState {
    /// Build a tab around a pane tree, focused on `active_pane`.
    ///
    /// The tab opens with no search session and an idle command status, so a
    /// freshly created tab reports nothing running until its shell says so.
    #[doc(hidden)]
    pub fn new(tree: PaneTree, active_pane: u64) -> Self {
        Self {
            tree: tree.into(),
            active_pane,
            search: None,
            pending_search_edit: None,
            command: CommandStatus::Idle,
        }
    }
}

impl sonicterm_ui::broadcast::BroadcastTab for TabState {
    fn pane_tree(&self) -> &PaneTree {
        self.tree.tree()
    }
}

impl App {
    pub(super) fn next_main_tab(&mut self) -> bool {
        let Some(tabs) = self.main_tabs_mut() else {
            // When: `main_tabs_mut` resolves nothing, so no tab bar exists to
            // advance and the caller must not be told focus moved.
            return false;
        };
        tabs.next();
        self.resize_visible_panes();
        if let Some(window) = self.main_window() {
            crate::app::frame_counters::request_native_redraw(window);
        }
        true
    }

    pub(super) fn prev_main_tab(&mut self) -> bool {
        let Some(tabs) = self.main_tabs_mut() else {
            // When: `main_tabs_mut` resolves nothing, so no tab bar exists to
            // step backward through.
            return false;
        };
        tabs.prev();
        self.resize_visible_panes();
        if let Some(window) = self.main_window() {
            crate::app::frame_counters::request_native_redraw(window);
        }
        true
    }

    pub(super) fn activate_main_tab(&mut self, idx: usize) -> bool {
        let Some(tabs) = self.main_tabs_mut() else {
            // When: `main_tabs_mut` resolves nothing, so `idx` names no tab that
            // could be brought to the front.
            return false;
        };
        tabs.activate(idx);
        self.resize_visible_panes();
        if let Some(window) = self.main_window() {
            crate::app::frame_counters::request_native_redraw(window);
        }
        true
    }

    pub(super) fn activate_last_main_tab(&mut self) -> bool {
        let Some(last) = self.main_tabs().map(|tabs| tabs.len().saturating_sub(1)) else {
            // When: `main_tabs` resolves nothing, so there is no `last` index to
            // activate.
            return false;
        };
        self.activate_main_tab(last)
    }
}

#[cfg(test)]
#[path = "tab_state_tests.rs"]
mod tab_state_tests;
