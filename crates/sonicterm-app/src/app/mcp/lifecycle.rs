//! The control server's life inside the App: starting and stopping it as `[mcp]` changes, and
//! answering the requests connection threads queue for the event loop.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use sonicterm_cfg::config::{McpConfig, McpRead};
use sonicterm_resource::CommittedReservation;
use sonicterm_types::{OwnerKind, ResourceAmount, ResourceClass};
use winit::event_loop::EventLoopProxy;

use sonicterm_mcp_server::dispatch::{clock_now, drain_budget, drain_within};
use sonicterm_mcp_server::{
    inspect, start_listener, EndpointGuard, EventSink, LoopCall, LoopEvent, LoopReply, LoopRequest,
    McpShared, PaneEntry, PaneMetadata, TabTitle,
};

use crate::app::owners::{tracking_only_owner_limits, OwnerGuard};
use crate::app::{App, CopyModeState, UserEvent, WindowId};

/// A running control server: its shared state, its endpoint and the config it runs with.
pub(crate) struct McpServer {
    /// State shared with the listener and every connection.
    pub(crate) shared: Arc<McpShared>,
    /// The endpoint path published to new panes as `SONICTERM_CONTROL`.
    pub(crate) endpoint: String,
    /// Removes the endpoint's file when the server is dropped; `None` in tests that bind nothing.
    /// Held only for its drop.
    pub(crate) _endpoint_guard: Option<EndpointGuard>,
    /// The `[mcp]` values the server runs with.
    pub(crate) config: McpConfig,
    /// Connection buffers charged to `owner`; declared first so they are released before it.
    pub(crate) charges: HashMap<ResourceClass, CommittedReservation>,
    /// The governor's process-level `Mcp` owner; `None` when it could not register.
    pub(crate) owner: Option<OwnerGuard>,
    /// `[mcp] read` is not set and the user has not been told yet what that now means.
    pub(crate) read_notice_due: bool,
}

/// What an unset `[mcp] read` now means, shown once each time the server starts without it.
pub(crate) const READ_UNSET_NOTICE: &str =
    "[mcp] read is not set: agents now see only agent-created \
panes. Set read = \"any\" to restore the previous default.";

// Lifecycle: McpServer drop calls stop on the listener and every connection; then
// `_endpoint_guard` removes the socket file, and `charges` and `owner` drop in order.
impl Drop for McpServer {
    fn drop(&mut self) {
        self.shared.stop();
        self.shared.sessions.taps.prune(&self.shared);
    }
}

/// Posts the server's events through `proxy`, as the App's own user events.
fn event_sink(proxy: EventLoopProxy<UserEvent>) -> EventSink {
    Box::new(move |event| proxy.send_event(user_event(event)).is_ok())
}

/// A sink that puts the App's events on `events`, so a headless test sees what the server posts;
/// a full or closed channel refuses the event as a stopped event loop would.
#[cfg(test)]
pub(crate) fn sink_to(events: std::sync::mpsc::SyncSender<UserEvent>) -> EventSink {
    Box::new(move |event| events.try_send(user_event(event)).is_ok())
}

/// The App's event for one of the server's.
pub(crate) fn user_event(event: LoopEvent) -> UserEvent {
    match event {
        LoopEvent::RequestWaiting => UserEvent::McpRequest,
        LoopEvent::PointerDue => UserEvent::McpPointer,
        LoopEvent::LocalViewReleased { pane_id, ticket } => {
            UserEvent::LocalViewReleased { pane_id, ticket }
        }
    }
}

impl App {
    /// Bring the server in line with `self.config.mcp`: start it, stop it, or change its control
    /// level. A reload that changes nothing in `[mcp]` leaves the server and its requests alone.
    pub(crate) fn reconcile_mcp(&mut self) {
        let wanted = self.config.mcp;
        let running = self.services.mcp_server.as_ref().map(|server| server.config);
        if running == Some(wanted) || (!wanted.enabled && running.is_none()) {
            // When: the `running` config already equals `wanted`, nothing changes.
            return;
        }
        if !wanted.enabled {
            // When: `wanted.enabled` is off, the server stops and its endpoint goes away.
            self.services.mcp_server = None;
            tracing::info!(target: "mcp", "control server stopped");
            return;
        }
        if let Some(server) = self.services.mcp_server.as_mut() {
            // When: server policy changes, revoke affected calls; a connection limit alone
            // only applies to new connections.
            let previous = server.config;
            server.shared.set_connection_limit(wanted.max_connections());
            // The scope in force, with the default resolved: an unset key and an explicit
            // "agent" read the same panes, so switching between them revokes nothing.
            let scope = McpConfig::read;
            if previous.control != wanted.control || scope(&previous) != scope(&wanted) {
                server.shared.set_control(wanted.control);
                server.shared.set_read(wanted.read());
            }
            if (previous.isolation, previous.create_anchor)
                != (wanted.isolation, wanted.create_anchor)
            {
                // A changed `isolation` or `create_anchor` revokes calls admitted under the old
                // scope, as a `control` change does.
                server.shared.set_agent_scope(wanted.isolation, wanted.create_anchor);
            }
            if previous.program_status_text != wanted.program_status_text
                || previous.io_tap != wanted.io_tap
            {
                // Both opt-ins share the generation fence; no queued call may outlive consent.
                server.shared.set_program_status_text(wanted.program_status_text);
            }
            server.shared.sessions.taps.prune(&server.shared);
            server.config = wanted;
            tracing::info!(
                target: "mcp",
                control = wanted.control.as_str(),
                read = wanted.read().as_str(),
                isolation = wanted.isolation.as_str(),
                create_anchor = wanted.create_anchor.as_str(),
                "control level changed"
            );
            return;
        }
        let shared = McpShared::new(wanted.control, self.event_loop_proxy.clone().map(event_sink));
        shared.set_read(wanted.read());
        shared.set_agent_scope(wanted.isolation, wanted.create_anchor);
        shared.set_program_status_text(wanted.program_status_text);
        shared.set_connection_limit(wanted.max_connections());
        match start_listener(&shared) {
            Ok((endpoint, guard)) => {
                tracing::info!(target: "mcp", control = wanted.control.as_str(), "control server started");
                let owner = self.register_mcp_owner();
                self.services.mcp_server = Some(McpServer {
                    shared,
                    endpoint,
                    _endpoint_guard: Some(guard),
                    config: wanted,
                    charges: HashMap::new(),
                    owner,
                    read_notice_due: wanted.read.is_none(),
                });
                if wanted.read.is_none() {
                    // The default changed under the user: say so in the log now and in a
                    // notification once a window can show it.
                    tracing::warn!(target: "mcp", "{READ_UNSET_NOTICE}");
                }
                self.show_mcp_read_notice_if_due();
            }
            Err(error) => {
                tracing::warn!(target: "mcp", %error, "control server could not start");
            }
        }
    }

    /// Show [`READ_UNSET_NOTICE`] once a main window exists to show it, if the running server
    /// started without `[mcp] read`. Called when the server starts and when the first main window
    /// appears, so a server started before any window still tells the user.
    pub(crate) fn show_mcp_read_notice_if_due(&mut self) {
        if self.registry.main_window_id.is_none() {
            // When: no `main_window_id` yet, the notice waits for the first main window.
            return;
        }
        let Some(server) = self.services.mcp_server.as_mut() else {
            // When: no `mcp_server` runs, there is nothing to announce.
            return;
        };
        if !std::mem::take(&mut server.read_notice_due) {
            // When: `read_notice_due` was not set or was already taken, nothing more is said.
            return;
        }
        self.show_notification_for_kind(
            self.frontmost_kind(),
            sonicterm_ui::overlays::NotificationLevel::Info,
            READ_UNSET_NOTICE.to_string(),
        );
    }

    /// Register the governor's `Mcp` owner below the process root. A server that cannot register
    /// still runs; its buffers are then missing from the ledger, which the log says.
    pub(crate) fn register_mcp_owner(&self) -> Option<OwnerGuard> {
        let root = self.governor.root_owner();
        match self.governor.create_child(root, OwnerKind::Mcp, tracking_only_owner_limits()) {
            Ok(owner) => Some(OwnerGuard::new(self.governor.clone(), owner)),
            Err(error) => {
                tracing::warn!(target: "mcp", ?error, "control server owner registration failed");
                None
            }
        }
    }

    /// Charge what every connection holds now to the `Mcp` owner. Runs with the retention sample,
    /// so the figure lags by at most one interval, like every other charge.
    pub(crate) fn charge_mcp_connections(&mut self) {
        if let Some(shared) =
            self.services.mcp_server.as_ref().map(|server| Arc::clone(&server.shared))
        {
            shared.sessions.taps.prune(&shared);
            self.prune_resume_tokens(&shared.sessions.tokens);
        }
        let Some(server) = self.services.mcp_server.as_mut() else {
            // When: no `mcp_server` runs, there is nothing to charge.
            return;
        };
        let Some(owner) = server.owner.as_ref().map(OwnerGuard::id) else {
            // When: the server has no `owner`, its buffers cannot be charged.
            return;
        };
        let amount = ResourceAmount {
            bytes: usize::try_from(server.shared.buffered())
                .unwrap_or(usize::MAX)
                .saturating_add(server.shared.sessions.taps.bytes()),
            items: usize::try_from(server.shared.connection_count()).unwrap_or(usize::MAX),
        };
        crate::app::retention::charge_classes(
            &self.governor,
            owner,
            &mut server.charges,
            [(ResourceClass::ControlConnection, amount)],
        );
    }

    /// The endpoint path new panes get as `SONICTERM_CONTROL`, while the server runs.
    pub(crate) fn mcp_endpoint(&self) -> Option<&str> {
        self.services.mcp_server.as_ref().map(|server| server.endpoint.as_str())
    }

    /// Answer every request connection threads queued for the event loop.
    pub(crate) fn drain_mcp_requests(&mut self) {
        let Some(shared) =
            self.services.mcp_server.as_ref().map(|server| Arc::clone(&server.shared))
        else {
            // When: no `mcp_server` runs, a late wake-up has nothing to answer.
            return;
        };
        // The drain yields after its budget, so input events interleave with many agents' calls;
        // what it did not reach goes back ahead of anything that arrived meanwhile.
        let budget = drain_budget();
        let requests = shared.take_requests();
        let rest = drain_within(requests, budget, clock_now, |request| {
            if let LoopCall::Screenshot { .. } = request.call {
                // When: the Screenshot request needs a fresh frame, transfer its sender without blocking the drain.
                self.begin_capture(&shared, request);
                return;
            }
            if let LoopCall::SendMouse { pane_id, .. } = request.call {
                // When: SendMouse requires native callbacks, transfer its one-shot sender to the pointer wake.
                super::mouse::queue(self, &shared, request, pane_id);
                return;
            }
            let reply = self.answer_mcp_request(&shared, &request);
            // A full or disconnected reply channel means the waiter already gave up.
            let _ = request.reply.try_send(reply);
            // The handled request drops here, so a notice's slot frees once; a re-queued one keeps it.
        });
        shared.requeue_front(rest);
    }

    /// Recheck a request against the server's current state, then do its work.
    fn answer_mcp_request(&mut self, shared: &McpShared, request: &LoopRequest) -> LoopReply {
        if request.revoked(shared) || Instant::now() >= request.deadline {
            // When: the request was `revoked` or its `deadline` passed, it is dropped unrun.
            return LoopReply::Refused("revoked", "the request was dropped before it ran".into());
        }
        if !request.claim.start() {
            // When: `start` lost to the waiting connection, which gave up after the checks above, its
            // client was told nothing ran, so nothing may.
            return LoopReply::Refused("revoked", "the request was dropped before it ran".into());
        }
        let access = shared.access(request.session);
        // Read tools see only the panes the session's `"agent"` scope reaches under
        // `read = "agent"`; the creator is SonicTerm's own record, so nothing a client sends widens it.
        let readable = |entry: &PaneEntry| access.reads(shared.read(), entry.creator);
        match &request.call {
            LoopCall::Screenshot { .. } => {
                // The synchronous handler cannot wait for a fresh frame.
                LoopReply::Refused("unavailable", "capture requires a presentation".into())
            }
            LoopCall::ListPanes { include_memory } => {
                let mut entries = self.mcp_pane_entries();
                entries.retain(readable);
                for entry in &mut entries {
                    // A label is program text from its source pane, so it is listed only to a caller
                    // that may read that pane; a gone source is readable only under `read = "any"`.
                    if let Some(TabTitle::Label { source, .. }) = entry.tab_title.as_deref() {
                        let source_readable = match source {
                            Some(creator) => access.reads(shared.read(), *creator),
                            None => shared.read() == McpRead::Any,
                        };
                        if !source_readable {
                            // The label's `source` pane is not readable, so it is withheld.
                            entry.tab_title = Some(Box::new(TabTitle::Unreadable));
                        }
                    }
                }
                // A device-wide figure covers unreadable panes too. Only the full read scope may request it.
                let metal = (*include_memory && shared.read() == McpRead::Any)
                    .then(|| self.metal_current_allocated_bytes())
                    .flatten();
                LoopReply::Panes(entries, metal)
            }
            LoopCall::Notice { text, .. } => {
                self.show_notification_for_kind(
                    self.frontmost_kind(),
                    sonicterm_ui::overlays::NotificationLevel::Info,
                    text.clone(),
                );
                LoopReply::Panes(Vec::new(), None)
            }
            LoopCall::CreatePane { anchor, placement, launch } => {
                self.mcp_create_pane(access, *anchor, *placement, launch.clone())
            }
            LoopCall::SendText { pane_id, text, submit } => {
                self.mcp_send_text(access, *pane_id, text, *submit)
            }
            LoopCall::SendKeys { pane_id, keys } => self.mcp_send_keys(access, *pane_id, keys),
            LoopCall::RunAction { pane_id, action } => {
                super::actions::run(self, access, *pane_id, *action)
            }
            LoopCall::Resize { target, size } => {
                super::resize::submit(self, access, *target, *size, request.deadline)
            }
            LoopCall::SendMouse { .. } => {
                LoopReply::Refused("unavailable", "pointer input requires native dispatch".into())
            }
            LoopCall::RunStart { pane_id, command } => {
                self.mcp_run_start(access, *pane_id, command)
            }
            LoopCall::ClosePane { pane_id } => self.mcp_close_pane(access, *pane_id),
            LoopCall::FocusPane { pane_id } => {
                self.mcp_focus_pane(&shared.sessions, access, *pane_id)
            }
            LoopCall::SetTitle { pane_id, title } => self.mcp_set_title(access, *pane_id, title),
            // The message's notice slot is freed when the request drops after this reply.
            LoopCall::Notify { pane_id, text, .. } => {
                self.mcp_notify(&shared.sessions, access, *pane_id, text)
            }
            // The departure's notice slot is freed when the request drops after this reply.
            LoopCall::AgentLeft { session, client, .. } => {
                self.mcp_agent_left(*session, client.as_deref());
                LoopReply::Notified
            }
            LoopCall::ClaimPanes { resume, own } => {
                self.mcp_claim_panes(&shared.sessions.tokens, access, resume, own)
            }
            LoopCall::ResolvePane { pane_id }
            | LoopCall::Inspect { pane_id }
            | LoopCall::Tap { pane_id, .. } => match self.mcp_resolve_pane(*pane_id) {
                Some(entry) if readable(&entry) => match &request.call {
                    LoopCall::Inspect { .. } => {
                        let pane = self.registry.pane(*pane_id).expect("resolved pane");
                        LoopReply::Inspection(Box::new(inspect::Target {
                            entry,
                            images: pane.inline_images.clone(),
                            shape: self.config.terminal.cursor_shape.as_str(),
                            blink: self.config.terminal.cursor_blink,
                        }))
                    }
                    LoopCall::Tap { action, .. } => {
                        super::io_tap::apply(self, shared, request, entry, action)
                    }
                    _ => LoopReply::Pane(entry),
                },
                Some(_) => LoopReply::Refused(
                    "out_of_scope",
                    format!(
                        "pane {pane_id} is outside [mcp] read = \"agent\" (the default); set \
                         read = \"any\" to let agents read every pane"
                    ),
                ),
                None => LoopReply::Refused("pane_gone", format!("no pane {pane_id}")),
            },
        }
    }

    /// Every window in the order agents see them: main first, then children in creation order.
    /// A pane's `window_index` is its window's position here, for the list and for one pane alike.
    pub(super) fn mcp_window_order(&self) -> Vec<WindowId> {
        #[cfg(test)]
        WINDOW_ORDERS.with(|orders| orders.set(orders.get() + 1));
        let mut windows: Vec<WindowId> = self.registry.windows.keys().copied().collect();
        windows.sort_by_key(|id| {
            let is_main = Some(*id) == self.registry.main_window_id;
            (!is_main, self.window_key(*id).map(|key| key.0))
        });
        windows
    }

    /// Every pane in every window, main first, then children in creation order. `list_panes` uses
    /// it; a tool that names one pane uses [`Self::mcp_resolve_pane`] instead.
    pub(crate) fn mcp_pane_entries(&self) -> Vec<PaneEntry> {
        let mut entries = Vec::new();
        for (window_index, window_id) in self.mcp_window_order().into_iter().enumerate() {
            let window = &self.registry.windows[&window_id];
            if window.role.is_report() {
                // When: the window `role` is a report window, it holds no terminal panes.
                continue;
            }
            for (tab_index, tab_state) in window.tab_states.iter().enumerate() {
                tab_state.tree.for_each_leaf(&mut |pane_id| {
                    entries.extend(self.mcp_entry(
                        window,
                        Some((window_index, tab_index)),
                        pane_id,
                    ));
                });
            }
        }
        entries
    }

    /// The handles for `pane_id` alone, without its UI position: one window is found, no window
    /// is ordered, and only this pane's handles are cloned. `None` when no terminal window holds
    /// the pane or it is mid-teardown.
    pub(crate) fn mcp_resolve_pane(&self, pane_id: u64) -> Option<PaneEntry> {
        let window = &self.registry.windows[&self.registry.window_of_pane(pane_id)?];
        if window.role.is_report() {
            // When: the `window` holding the pane is a report window, it is no terminal pane.
            return None;
        }
        self.mcp_entry(window, None, pane_id)
    }

    /// The UI position `list_panes` would report for `pane_id`, for tests that check both paths
    /// agree.
    #[cfg(test)]
    pub(crate) fn mcp_pane_metadata(&self, pane_id: u64) -> Option<PaneMetadata> {
        let slot = self.registry.locate_pane(pane_id)?;
        let window = &self.registry.windows[&slot.window_id];
        if window.role.is_report() {
            // When: the `window` holding the pane is a report window, it is no terminal pane.
            return None;
        }
        let window_index = self.mcp_window_order().iter().position(|id| *id == slot.window_id)?;
        self.mcp_entry(window, Some((window_index, slot.tab_index)), pane_id)?.metadata
    }

    /// One pane's entry, cloning only its own shared handles; `None` when `pane_id` is a leaf
    /// whose pane is already gone, as during teardown.
    fn mcp_entry(
        &self,
        window: &crate::app::WindowState,
        position: Option<(usize, usize)>,
        pane_id: u64,
    ) -> Option<PaneEntry> {
        let pane = window.panes.get(&pane_id)?;
        // The label comes from the tab bar, not the parser, so it is what the tab shows. Its source
        // is the pane it was last built from, else the tab's active pane, which a new tab starts on.
        let tab_title = position.and_then(|(_, tab_index)| {
            let tab = window.tabs.tabs().get(tab_index)?;
            let source_pane = tab
                .label_source_pane
                .or_else(|| window.tab_states.get(tab_index).map(|state| state.active_pane));
            let source = source_pane
                .and_then(|source_pane| window.panes.get(&source_pane))
                .map(|source| source.creator);
            Some(Box::new(TabTitle::Label { text: tab.title.clone(), source }))
        });
        let metadata = match position {
            Some((window_index, tab_index)) => {
                let tab_state = window.tab_states.get(tab_index)?;
                Some(PaneMetadata {
                    window_index,
                    tab_index,
                    active: tab_index == window.tabs.active_index()
                        && tab_state.active_pane == pane_id,
                    readonly: window.copy_mode.as_ref().is_some_and(CopyModeState::is_read_only),
                })
            }
            None => None,
        };
        #[cfg(test)]
        ENTRIES_BUILT.with(|built| built.set(built.get() + 1));
        Some(PaneEntry {
            pane_id,
            metadata,
            tab_title,
            creator: pane.creator,
            parser: Arc::clone(&pane.parser),
            server: self.services.mcp_server.as_ref().map(|server| Arc::clone(&server.shared)),
            output_generation: Arc::clone(&pane.output_generation),
            exit_status: Arc::clone(&pane.exit_status),
            change_signal: Arc::clone(&pane.change_signal),
            run_typed_at: Arc::clone(&pane.run_typed_at),
            agent_run: Arc::clone(&pane.agent_run),
        })
    }
}

#[cfg(test)]
thread_local! {
    /// Entries built on this thread, so a test can tell resolving one pane from listing them all.
    pub(crate) static ENTRIES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Window orderings computed on this thread, so a test can tell that resolving one pane ordered
    /// no windows.
    pub(crate) static WINDOW_ORDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "lifecycle_claim_tests.rs"]
mod lifecycle_claim_tests;
