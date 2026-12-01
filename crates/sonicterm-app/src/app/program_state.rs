//! Program-reported state outside the grid: `OSC 9;4` progress mirrored to the platform progress
//! surfaces, OSC 9 / OSC 777 notifications shown as one coalescing toast, and the OSC 7501 tab
//! marker with its focus, key and exit lifetimes.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use sonicterm_cfg::config::Osc9Delivery;
use sonicterm_ui::status_line::{
    ellipsize_middle_bytes, sanitize_display_text, SanitizeLimits, SanitizePolicy,
};
use winit::window::WindowId;

use super::{App, FrontmostKind};
use crate::taskbar_progress::{
    ProgressReport, ProgressState, ProgressSurface, TaskbarProgressBackend,
};

/// At most one delivery per surface per interval; the last value of a burst lands at its end.
pub(super) const PROGRESS_DELIVERY_INTERVAL: Duration = Duration::from_millis(250);
/// A report clears this long after the sync that first saw it, so a program killed mid-run leaves
/// no bar behind (kitty).
pub(super) const PROGRESS_STALE_AFTER: Duration = Duration::from_secs(60);
/// A normal report at 100 % clears this long after the sync that first saw it (kitty).
pub(super) const PROGRESS_DONE_STALE_AFTER: Duration = Duration::from_secs(5);
/// How long a program toast stays up.
pub(super) const TOAST_DURATION: Duration = Duration::from_secs(5);
/// A notification from any pane this soon after a toast appears joins it.
const TOAST_ANY_PANE_WINDOW: Duration = Duration::from_secs(1);
/// Deliveries the perf harness's counting surface keeps; older ones are dropped first.
const RECORDED_DELIVERIES_MAX: usize = 1024;
/// What the perf harness's counting surface received: when, and the percent or `None` for a clear.
type RecordedDeliveries = std::rc::Rc<std::cell::RefCell<Vec<(Instant, Option<u8>)>>>;
/// The `+N more` count stops here and reads `+99 more`.
pub(super) const TOAST_MAX_MORE: u32 = 99;
/// Display caps after sanitizing, middle-ellipsized on a grapheme boundary.
const TITLE_MAX_BYTES: usize = 256;
const BODY_MAX_BYTES: usize = 1024;

/// The toast on screen. It keeps the first notification and a count, never the coalesced text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProgramToast {
    /// The window showing it.
    pub(super) window_id: WindowId,
    /// The pane whose notification opened it.
    pub(super) pane_id: u64,
    /// When it appeared.
    pub(super) shown_at: Instant,
    /// When it closes.
    pub(super) expires_at: Instant,
    /// The origin cue, `⟨tab N⟩`, whose brackets the sanitizer removes from all program text.
    pub(super) origin: String,
    /// The first notification's sanitized title; empty for OSC 9.
    pub(super) title: String,
    /// The first notification's sanitized body.
    pub(super) body: String,
    /// Notifications coalesced into it, saturating at [`TOAST_MAX_MORE`].
    pub(super) more: u32,
    /// The bubble text last shown, so a replaced bubble is not mistaken for this toast.
    pub(super) message: String,
    /// The OSC 99 id of the notification shown, which a later one from the same pane replaces.
    pub(super) id: Option<String>,
}

/// What one progress surface wants and what it last received.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Slot {
    desired: Option<ProgressReport>,
    delivered: Option<ProgressReport>,
}

/// The App's program-reported state.
#[derive(Default)]
pub(crate) struct ProgramState {
    /// Each pane's active report and the update sequence that set it; the newest wins app-wide.
    reports: HashMap<u64, (ProgressReport, u64)>,
    /// Each pane's stale-progress deadline and the report sequence it was armed for; a deadline
    /// clears only that report, never a newer one or another pane's.
    expiry: HashMap<u64, (u64, Instant)>,
    next_sequence: u64,
    slots: HashMap<ProgressSurface, Slot>,
    /// Each live surface's last delivery, kept across a clear until its interval passes, so a set
    /// right after a clear still waits for the rate limit.
    last_delivery: HashMap<ProgressSurface, Instant>,
    /// Values delivered to any surface, cumulative; the frame counters read its growth.
    delivered: u64,
    pub(super) toast: Option<ProgramToast>,
    pub(super) backend: Option<Box<dyn TaskbarProgressBackend>>,
    /// The perf harness's counting surface's record, when it is installed.
    recorded: Option<RecordedDeliveries>,
}

impl std::fmt::Debug for ProgramState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProgramState")
            .field("reports", &self.reports.len())
            .field("slots", &self.slots)
            .field("toast", &self.toast)
            .field("backend", &self.backend.is_some())
            .finish()
    }
}

/// One terminal window as progress selection sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WindowProgress {
    /// The native window handle, when the platform has one.
    pub(super) native: Option<isize>,
    /// The focused pane of its active tab.
    pub(super) active_pane: Option<u64>,
    /// Every pane it holds.
    pub(super) panes: Vec<u64>,
}

/// What every live surface should show. Per window (Windows): each window's focused pane.
/// App-wide: the most recently updated active report in any terminal window, so the next most
/// recent shows when it ends, and nothing once none is left or no terminal window remains.
pub(super) fn desired_progress(
    enabled: bool,
    per_window: bool,
    windows: &[WindowProgress],
    reports: &HashMap<u64, (ProgressReport, u64)>,
) -> HashMap<ProgressSurface, Option<ProgressReport>> {
    let report_of = |pane: &u64| reports.get(pane).filter(|_| enabled).copied();
    if per_window {
        // When: per_window, each window's taskbar button shows its own focused pane.
        return windows
            .iter()
            .filter_map(|window| {
                let native = window.native?;
                let report = window.active_pane.as_ref().and_then(report_of);
                Some((ProgressSurface::Window(native), report.map(|(report, _)| report)))
            })
            .collect();
    }
    let newest = windows
        .iter()
        .flat_map(|window| window.panes.iter())
        .filter_map(report_of)
        .max_by_key(|(_, sequence)| *sequence)
        .map(|(report, _)| report);
    HashMap::from([(ProgressSurface::App, newest)])
}

impl ProgramState {
    /// Record `pane_id`'s report, or forget it on `None`. A report with no percent keeps the
    /// pane's last one; with none before, it stays `None`, which every backend shows as 0.
    pub(super) fn note_progress(&mut self, pane_id: u64, report: Option<ProgressReport>) {
        match report {
            Some(mut report) => {
                let last = self.reports.get(&pane_id).and_then(|(last, _)| last.percent);
                report.percent = report.percent.or(last);
                self.next_sequence += 1;
                self.reports.insert(pane_id, (report, self.next_sequence));
            }
            None => {
                self.reports.remove(&pane_id);
                self.expiry.remove(&pane_id);
            }
        }
    }

    /// Arm a deadline for each report without one (`PROGRESS_DONE_STALE_AFTER` after a normal
    /// report at 100 %, else `PROGRESS_STALE_AFTER`), drop each report whose own deadline passed by
    /// `now`, and return the next deadline.
    fn expire_stale(&mut self, now: Instant) -> Option<Instant> {
        let reports = &self.reports;
        // A deadline armed for a replaced or removed report is dropped, so it can clear nothing.
        self.expiry.retain(|pane_id, (sequence, _)| {
            reports.get(pane_id).is_some_and(|(_, current)| current == sequence)
        });
        for (pane_id, (report, sequence)) in reports {
            let done = report.state == ProgressState::Normal && report.percent == Some(100);
            let lifetime = if done { PROGRESS_DONE_STALE_AFTER } else { PROGRESS_STALE_AFTER };
            self.expiry.entry(*pane_id).or_insert((*sequence, now + lifetime));
        }
        let expired: Vec<u64> = self
            .expiry
            .iter()
            .filter(|(_, (_, deadline))| *deadline <= now)
            .map(|(pane_id, _)| *pane_id)
            .collect();
        for pane_id in expired {
            self.reports.remove(&pane_id);
            self.expiry.remove(&pane_id);
        }
        self.expiry.values().map(|(_, deadline)| *deadline).min()
    }

    /// Whether nothing is reported and nothing is shown, so a sync has no work.
    fn idle(&self) -> bool {
        self.reports.is_empty() && self.slots.is_empty()
    }

    /// Apply `desired` at `now` and deliver every surface whose value changed and whose interval
    /// passed (`immediate` skips the interval, for a disabling reload). A surface absent from
    /// `desired` belonged to a closed window and is dropped undelivered. Returns the next
    /// trailing-edge delivery.
    pub(super) fn deliver_due(
        &mut self,
        desired: HashMap<ProgressSurface, Option<ProgressReport>>,
        now: Instant,
        immediate: bool,
        backend: &mut dyn TaskbarProgressBackend,
    ) -> Option<Instant> {
        self.slots.retain(|surface, _| desired.contains_key(surface));
        self.last_delivery.retain(|surface, at| {
            desired.contains_key(surface) && now < *at + PROGRESS_DELIVERY_INTERVAL
        });
        for (surface, report) in desired {
            self.slots.entry(surface).or_default().desired = report;
        }
        let mut next = None::<Instant>;
        for (surface, slot) in &mut self.slots {
            if slot.desired == slot.delivered {
                // When: the surface already shows desired, there is nothing to send.
                continue;
            }
            let ready_at = match self.last_delivery.get(surface) {
                Some(at) if !immediate => *at + PROGRESS_DELIVERY_INTERVAL,
                _ => now,
            };
            if now < ready_at {
                // When: now is before ready_at, the newest value waits for its trailing edge.
                next = Some(next.map_or(ready_at, |next| next.min(ready_at)));
                continue;
            }
            backend.deliver(*surface, slot.desired);
            self.delivered += 1;
            slot.delivered = slot.desired;
            self.last_delivery.insert(*surface, now);
        }
        // A surface that shows nothing and wants nothing needs no slot; its last delivery time
        // stays in `last_delivery` until the interval passes.
        self.slots.retain(|_, slot| slot.desired.is_some() || slot.delivered.is_some());
        next
    }
}

/// Whether a notification should also raise a desktop notification: only with `desktop`, and
/// only while `focused` is false (its window on Windows and Linux, any SonicTerm window on macOS,
/// which hides a banner while the app is active).
pub(super) fn wants_desktop(delivery: Osc9Delivery, focused: bool) -> bool {
    delivery == Osc9Delivery::Desktop && !focused
}

/// `text` through the shared program-text sanitizer, then capped at `max_bytes`.
fn sanitized(text: &str, max_bytes: usize) -> String {
    let limits = SanitizeLimits {
        max_bytes: sonicterm_vt::vt::MAX_NOTIFY_BYTES,
        max_columns: usize::MAX,
        collapse_whitespace: true,
    };
    ellipsize_middle_bytes(&sanitize_display_text(text, SanitizePolicy::Program, limits), max_bytes)
}

/// Whether a notification keeps any text after the program-text sanitizer, so it can be shown.
pub(super) fn has_visible_text(title: Option<&str>, body: &str) -> bool {
    !sanitized(body, BODY_MAX_BYTES).is_empty()
        || title.is_some_and(|title| !sanitized(title, TITLE_MAX_BYTES).is_empty())
}

impl App {
    /// Install the platform progress surface; without one, progress reports reach no surface.
    pub(crate) fn set_taskbar_progress_backend(
        &mut self,
        backend: Box<dyn TaskbarProgressBackend>,
    ) {
        self.program.backend = Some(backend);
    }

    /// Perf-harness seam: install a progress surface that shows nothing, so a run without a
    /// platform shell still syncs, counts and records every delivery. It is app-wide on every
    /// platform, so a window without a native handle still records on Windows; per-window
    /// selection has its own unit test. [`Self::__take_taskbar_progress_deliveries`] reads it.
    #[doc(hidden)]
    pub fn __install_counting_taskbar_progress(&mut self) {
        /// Records every value it is asked to show and shows none.
        struct Counting(RecordedDeliveries);
        impl TaskbarProgressBackend for Counting {
            fn per_window(&self) -> bool {
                false
            }

            fn deliver(&mut self, _surface: ProgressSurface, report: Option<ProgressReport>) {
                let mut recorded = self.0.borrow_mut();
                // A full record drops its oldest delivery to make room for this one.
                if recorded.len() == RECORDED_DELIVERIES_MAX {
                    recorded.remove(0);
                }
                // A report with no percent records 0, as every backend shows it.
                recorded.push((Instant::now(), report.map(|report| report.percent.unwrap_or(0))));
            }
        }
        let recorded = RecordedDeliveries::default();
        self.program.recorded = Some(std::rc::Rc::clone(&recorded));
        self.program.backend = Some(Box::new(Counting(recorded)));
    }

    /// Perf-harness seam: take what the counting surface received since the last take, in order,
    /// as (when, percent or `None` for a clear); empty when it is not installed.
    #[doc(hidden)]
    pub fn __take_taskbar_progress_deliveries(&mut self) -> Vec<(Instant, Option<u8>)> {
        self.program.recorded.as_ref().map(|recorded| recorded.take()).unwrap_or_default()
    }

    /// Apply one program-state event a VT worker sent; any other event is ignored.
    pub(super) fn handle_program_event(&mut self, event: super::UserEvent) {
        match event {
            super::UserEvent::ProgramProgress { pane_id, report } => {
                self.note_program_progress(pane_id, report);
            }
            super::UserEvent::ProgramNotify { pane_id, title, body, id, occasion, more } => {
                let now = self.dispatch_now();
                self.handle_program_notice(
                    pane_id,
                    (title.as_deref(), &body),
                    id,
                    occasion,
                    more,
                    now,
                );
            }
            _ => {
                // When: event is not a program-state event, the event loop routes it elsewhere.
            }
        }
    }

    /// Record a pane's progress change from its VT worker.
    pub(super) fn note_program_progress(&mut self, pane_id: u64, report: Option<ProgressReport>) {
        self.program.note_progress(pane_id, report);
        self.note_status_line(|counters| counters.program_progress += 1);
    }

    /// Bring every platform progress surface to what it should show, rate-limited per surface.
    /// Returns the next trailing-edge delivery, if one is waiting.
    pub(super) fn sync_taskbar_progress(&mut self, now: Instant) -> Option<Instant> {
        if self.program.idle() || self.program.backend.is_none() {
            // When: nothing is reported or shown, or no backend exists, there is nothing to do.
            return None;
        }
        let live: HashSet<u64> = self
            .registry
            .windows
            .values()
            .flat_map(|window| window.panes.keys().copied())
            .collect();
        self.program.reports.retain(|pane_id, _| live.contains(pane_id));
        // Expiry runs before arbitration, so an expired report never wins a surface.
        let expiry = self.program.expire_stale(now);
        let windows: Vec<WindowProgress> = self
            .registry
            .windows
            .values()
            .filter(|window| window.role == super::WindowRole::Terminal)
            .map(|window| WindowProgress {
                native: window.window.as_deref().and_then(native_handle),
                active_pane: window
                    .tab_states
                    .get(window.tabs.active_index())
                    .map(|tab| tab.active_pane),
                panes: window.panes.keys().copied().collect(),
            })
            .collect();
        let enabled = self.config.notifications.taskbar_progress;
        let mut backend = self.program.backend.take()?;
        let desired =
            desired_progress(enabled, backend.per_window(), &windows, &self.program.reports);
        let delivered_before = self.program.delivered;
        let next = self.program.deliver_due(desired, now, !enabled, backend.as_mut());
        self.program.backend = Some(backend);
        let delivered = self.program.delivered - delivered_before;
        self.note_status_line(|counters| counters.taskbar_deliveries += delivered);
        // The earlier of the trailing-edge delivery and the next stale-progress expiry.
        next.into_iter().chain(expiry).min()
    }

    /// Clear every surface that shows progress and release the backend, at App shutdown.
    pub(super) fn shutdown_taskbar_progress(&mut self) {
        let Some(mut backend) = self.program.backend.take() else {
            // When: no backend was installed, no surface ever showed anything.
            return;
        };
        for (surface, slot) in self.program.slots.drain() {
            if slot.delivered.is_some() {
                backend.deliver(surface, None);
            }
        }
        self.program.reports.clear();
        backend.shutdown();
    }

    /// Show a batch of OSC 9 or 777 notifications from `pane_id`: the first one and `more` after it.
    #[cfg(test)]
    pub(super) fn handle_program_notify(
        &mut self,
        pane_id: u64,
        title: Option<&str>,
        body: &str,
        more: u32,
        now: Instant,
    ) {
        self.show_program_notice(pane_id, (title, body), None, more, now);
    }

    /// Show a batch of notifications from `pane_id` of one `occasion`, with its OSC 99 `id`, when
    /// the occasion allows it now: `unfocused` only while the pane is not the active pane of the
    /// focused window, `invisible` only while it is not drawn. A suppressed one marks nothing.
    pub(super) fn handle_program_notice(
        &mut self,
        pane_id: u64,
        (title, body): (Option<&str>, &str),
        id: Option<String>,
        occasion: sonicterm_vt::vt::NotifyOccasion,
        more: u32,
        now: Instant,
    ) {
        if self.notice_suppressed(pane_id, occasion) {
            // When: the `occasion` rules the notification out now, the program asked not to see it.
            return;
        }
        self.show_program_notice(pane_id, (title, body), id, more, now);
    }

    /// Whether `occasion` rules out a notification from `pane_id` now.
    fn notice_suppressed(&self, pane_id: u64, occasion: sonicterm_vt::vt::NotifyOccasion) -> bool {
        use sonicterm_vt::vt::NotifyOccasion;
        let place = self.registry.windows.iter().find_map(|(id, window)| {
            let index = window.tab_states.iter().position(|tab| tab.tree.contains_pane(pane_id))?;
            Some((*id, window, index))
        });
        let Some((window_id, window, tab_index)) = place else {
            // When: no window holds the pane, there is nothing to show it in either way.
            return false;
        };
        let in_active_tab = window.tabs.active_index() == tab_index;
        let tab = &window.tab_states[tab_index];
        match occasion {
            NotifyOccasion::Always => false,
            NotifyOccasion::Unfocused => {
                let focused_window = self.registry.frontmost_window == Some(window_id);
                focused_window && in_active_tab && tab.active_pane == pane_id
            }
            NotifyOccasion::Invisible => {
                let zoomed_away = tab.tree.zoomed_pane_id().is_some_and(|zoomed| zoomed != pane_id);
                // Windows reports no occlusion, so a minimized window is read from the window
                // itself; a platform that cannot tell answers `None`, read as not minimized.
                let minimized = window.window.as_ref().and_then(|native| native.is_minimized());
                let hidden = window_hidden(
                    window.redraw.native_occluded,
                    window.redraw.backend_occluded,
                    minimized,
                );
                in_active_tab && !zoomed_away && !hidden
            }
        }
    }

    /// Show notifications from `pane_id`; a toast already showing this pane's notification with
    /// the same OSC 99 `id` is replaced, not counted.
    fn show_program_notice(
        &mut self,
        pane_id: u64,
        (title, body): (Option<&str>, &str),
        id: Option<String>,
        more: u32,
        now: Instant,
    ) {
        self.note_status_line(|counters| counters.program_notifies += 1);
        let delivery = self.config.notifications.osc9;
        if delivery == Osc9Delivery::Off {
            // When: delivery is Osc9Delivery::Off, program notifications are ignored.
            return;
        }
        let title = title.map(|title| sanitized(title, TITLE_MAX_BYTES)).unwrap_or_default();
        let body = sanitized(body, BODY_MAX_BYTES);
        if title.is_empty() && body.is_empty() {
            // When: sanitizing left neither a title nor a body, there is nothing to show.
            return;
        }
        let Some((window_id, tab_index)) = self.registry.windows.iter().find_map(|(id, window)| {
            let index = window.tab_states.iter().position(|tab| tab.tree.contains_pane(pane_id))?;
            Some((*id, index))
        }) else {
            // When: no window holds pane_id, the pane closed before its notification arrived.
            return;
        };
        self.mark_program_notify(window_id, tab_index);
        let coalesce = self.program.toast.as_ref().is_some_and(|toast| {
            let shown = now < toast.expires_at
                && self.registry.windows.get(&toast.window_id).is_some_and(|window| {
                    window
                        .notification
                        .as_ref()
                        .is_some_and(|bubble| bubble.message == toast.message)
                });
            let replaced = id.is_some() && toast.pane_id == pane_id && toast.id == id;
            shown
                && !replaced
                && (toast.pane_id == pane_id || now < toast.shown_at + TOAST_ANY_PANE_WINDOW)
        });
        if coalesce {
            // When: coalesce holds, the visible toast only counts this batch.
            self.coalesce_program_toast(more.saturating_add(1));
            self.note_status_line(|counters| counters.program_toast_redraws += 1);
            return;
        }
        // Every program notification opens with its tab's cue, so none reads as SonicTerm's own.
        let tab = (tab_index + 1).to_string();
        let origin = self.i18n.t_args("program-notify-tab", Some(&[("tab", tab.as_str())]));
        let more = more.min(TOAST_MAX_MORE);
        if more > 0 {
            // A first batch can already hold coalesced notifications; only the count is logged.
            tracing::debug!(target: "sonicterm_app::app", pane_id, more = u64::from(more), "program notifications coalesced");
        }
        let message = self.program_toast_message(&origin, &title, &body, more);
        if let Some(previous) = self.program.toast.take() {
            // Only one program toast is visible: a stale one in another window closes.
            if let Some(window) = self.registry.windows.get_mut(&previous.window_id) {
                if window
                    .notification
                    .as_ref()
                    .is_some_and(|bubble| bubble.message == previous.message)
                {
                    window.notification = None;
                    window.request_window_redraw();
                }
            }
        }
        let expires_at = now + TOAST_DURATION;
        let kind = if Some(window_id) == self.registry.main_window_id {
            FrontmostKind::Main
        } else {
            // When: window_id is not the main window, the toast shows in that child window.
            FrontmostKind::Child(window_id)
        };
        self.show_notification_for_kind_until(
            kind,
            sonicterm_ui::overlays::NotificationLevel::Info,
            message.clone(),
            Some(expires_at),
        );
        // Showing the toast requested its window's redraw.
        self.note_status_line(|counters| counters.program_toast_redraws += 1);
        // macOS hides a banner while the app is active, so there any focused window counts.
        let focused = match cfg!(target_os = "macos") {
            true => self.registry.frontmost_window.is_some(),
            false => self.registry.frontmost_window == Some(window_id),
        };
        // A desktop notification is raised too, its title opening with the same origin cue.
        if wants_desktop(delivery, focused) {
            let mut desktop_title = origin.clone();
            if !title.is_empty() {
                desktop_title.push(' ');
                desktop_title.push_str(&title);
            }
            let native_id =
                id.as_deref().map(|id| super::desktop_notify::native_notice_id(pane_id, id));
            super::command_events::notify_program(&desktop_title, &body, native_id);
        }
        self.program.toast = Some(ProgramToast {
            window_id,
            pane_id,
            shown_at: now,
            expires_at,
            origin,
            title,
            body,
            more,
            message,
            id,
        });
    }

    /// Add `count` notifications to the visible toast's `+N more` and redraw it.
    fn coalesce_program_toast(&mut self, count: u32) {
        let Some(toast) = self.program.toast.as_ref() else {
            // When: no toast exists, there is nothing to add to.
            return;
        };
        let more = toast.more.saturating_add(count).min(TOAST_MAX_MORE);
        let message = self.program_toast_message(&toast.origin, &toast.title, &toast.body, more);
        let Some(toast) = self.program.toast.as_mut() else {
            // When: the toast vanished while the message was formatted, there is nothing to update.
            return;
        };
        toast.more = more;
        toast.message = message.clone();
        let window_id = toast.window_id;
        tracing::debug!(target: "sonicterm_app::app", pane_id = toast.pane_id, more = u64::from(more), "program notifications coalesced");
        if let Some(window) = self.registry.windows.get_mut(&window_id) {
            if let Some(bubble) = window.notification.as_mut() {
                bubble.message = message;
            }
            window.request_window_redraw();
        }
    }

    /// The toast text: `⟨tab N⟩ title: body` (`⟨tab N⟩ body` without a title), and `+N more`
    /// when notifications were coalesced.
    fn program_toast_message(&self, origin: &str, title: &str, body: &str, more: u32) -> String {
        let mut message = origin.to_owned();
        let text = match (title.is_empty(), body.is_empty()) {
            (false, false) => format!("{title}: {body}"),
            (false, true) => title.to_owned(),
            _ => body.to_owned(),
        };
        message.push(' ');
        message.push_str(&text);
        if more > 0 {
            let count = more.to_string();
            message.push(' ');
            message.push_str(
                &self.i18n.t_args("program-notify-more", Some(&[("count", count.as_str())])),
            );
        }
        message
    }

    /// Mark the notified tab, when a shown strip lists `alerts` with the `notify` source.
    fn mark_program_notify(&mut self, window_id: WindowId, tab_index: usize) {
        let Some(window) = self.registry.windows.get_mut(&window_id) else {
            // When: window_id closed, there is no tab to mark.
            return;
        };
        if !window.alert_settings.is_some_and(|settings| settings.notify) {
            // When: alert_settings has no notify source, notifications mark nothing.
            return;
        }
        if window.tabs.mark(tab_index, |marks| marks.notify = true) {
            window.request_window_redraw();
        }
    }
}

/// The platform's native handle for `window`: the HWND on Windows, `None` elsewhere.
fn native_handle(window: &winit::window::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// The program-status marker of a tab whose panes are `leaves`: the most urgent record of any of
/// them, ties going to the most recent change, as kitty ranks them; idle shows nothing.
pub(super) fn tab_status_marker(
    leaves: &[u64],
    panes: &HashMap<u64, super::PaneState>,
) -> Option<sonicterm_ui::tabs::StatusMarker> {
    use sonicterm_ui::tabs::StatusMarker;
    use sonicterm_vt::vt::StatusState;
    let top = leaves
        .iter()
        .filter_map(|pane_id| panes.get(pane_id)?.program_status.top)
        .max_by_key(|top| (top.state.urgency(), top.changed_at))?;
    match top.state {
        StatusState::Blocked => Some(StatusMarker::Blocked),
        StatusState::Error => Some(StatusMarker::Error),
        StatusState::Done => Some(StatusMarker::Done),
        StatusState::Working => Some(StatusMarker::Working(top.progress)),
        StatusState::Idle => None,
    }
}

/// Whether an agent in the tab of `leaves` needs the user: the most urgent record of its panes is
/// blocked or error. Read from the panes, so a window that has not drawn since still answers.
pub(super) fn tab_needs_you(leaves: &[u64], panes: &HashMap<u64, super::PaneState>) -> bool {
    use sonicterm_ui::tabs::StatusMarker;
    matches!(tab_status_marker(leaves, panes), Some(StatusMarker::Blocked | StatusMarker::Error))
}

impl super::PaneState {
    /// Store `summary` when it is newer than the stored one; returns whether it was stored. A
    /// worker summary older than an acknowledgment the App already applied is dropped.
    pub(super) fn store_program_status(
        &mut self,
        summary: sonicterm_vt::vt::StatusSummary,
    ) -> bool {
        if summary.generation <= self.program_status.generation {
            // When: `summary` is not newer, it would bring back a record the App already ended.
            return false;
        }
        self.program_status = summary;
        true
    }

    /// The user saw the pane: end its done and error records under the parser lock and store the
    /// new summary. Locks only while the parser's own flag says such a record is held, so a record
    /// whose summary event is still queued is acknowledged too. Returns whether any ended.
    pub(super) fn acknowledge_program_status(&mut self) -> bool {
        if !self.status_unseen.load(std::sync::atomic::Ordering::SeqCst) {
            // When: `status_unseen` is clear, the parser holds no done or error record to end.
            return false;
        }
        let mut parser = crate::app::frame_counters::lock_parser(&self.parser);
        let ended = parser.acknowledge_program_status();
        let summary = parser.program_status_summary();
        drop(parser);
        self.store_program_status(summary);
        ended
    }

    /// A done arrived, in the summary of `generation`, while the user looks at the pane: end its
    /// done records under the parser lock and store the new summary, so it marks nothing; an
    /// error stays for a key or a focus edge. Only while the parser is still at `generation`: a
    /// later report already parsed has its own summary queued, which is judged on its own and
    /// acknowledges its done then, so this never stores or ends what a later report brought.
    /// Returns whether any ended.
    pub(super) fn acknowledge_done_status(&mut self, generation: u64) -> bool {
        if !self.status_unseen.load(std::sync::atomic::Ordering::SeqCst) {
            // When: `status_unseen` is clear, the parser holds no done or error record to end.
            return false;
        }
        let mut parser = crate::app::frame_counters::lock_parser(&self.parser);
        if parser.program_status().generation() != generation {
            // When: the parser moved past `generation`, a later report's summary is queued.
            return false;
        }
        let ended = parser.acknowledge_done_status();
        let summary = parser.program_status_summary();
        drop(parser);
        self.store_program_status(summary);
        ended
    }

    /// The child exited: end working, blocked and idle records and store the new summary.
    /// Returns whether any ended.
    pub(super) fn end_transient_program_status(&mut self) -> bool {
        let mut parser = crate::app::frame_counters::lock_parser(&self.parser);
        let ended = parser.end_transient_program_status();
        let summary = parser.program_status_summary();
        drop(parser);
        self.store_program_status(summary);
        ended
    }
}

/// Acknowledge, on the edge where it becomes seen, the pane `focused` of window `win_id`: a pane
/// that just became visible there (S1), including one moved in from another window or one whose
/// window was uncovered, sees its done and error records end. Returns whether any ended.
pub(super) fn acknowledge_focused_status(
    window: &mut super::WindowState,
    win_id: WindowId,
    focused: Option<u64>,
) -> bool {
    let mut ended = false;
    for (pane_id, pane) in window.panes.iter_mut() {
        let now_focused = (Some(*pane_id) == focused).then_some(win_id);
        if now_focused.is_some() && pane.status_focused != now_focused {
            ended |= pane.acknowledge_program_status();
        }
        pane.status_focused = now_focused;
    }
    ended
}

impl App {
    /// Store a pane's OSC 7501 summary from its VT worker and redraw the window holding it, so the
    /// owning tab's marker follows even when the pane's split or tab is not shown. Advisory only:
    /// nothing is focused, typed or notified.
    pub(super) fn note_program_status(
        &mut self,
        pane_id: u64,
        summary: sonicterm_vt::vt::StatusSummary,
    ) {
        let stored =
            self.registry.pane_mut(pane_id).is_some_and(|pane| pane.store_program_status(summary));
        let seen = self
            .registry
            .window_of_pane(pane_id)
            .is_some_and(|window_id| self.visible(window_id, Some(pane_id)));
        if stored && seen && summary.unseen {
            // A done the user is looking at is seen as it arrives, so it marks nothing (S1). It
            // ends only what this summary carried, so each queued report is judged against the
            // state the previous one left (rule 2).
            if let Some(pane) = self.registry.pane_mut(pane_id) {
                pane.acknowledge_done_status(summary.generation);
            }
        }
        if stored {
            self.redraw_window_of_pane(pane_id);
        }
        self.record_needs_you();
    }

    /// Whether the user sees it now (Terms, visible), the one test S1, rule 1 and the A14 visit
    /// share. With `pane` None, whether `window_id`'s active tab is visible: the window holds
    /// keyboard focus and is neither covered nor minimized. With a pane, also that the pane is
    /// that tab's active pane, which no other pane's zoom can hide, since S1 marks panes.
    pub(super) fn visible(&self, window_id: WindowId, pane: Option<u64>) -> bool {
        if self.keyboard_window() != Some(window_id) {
            // When: `window_id` does not hold keyboard focus, nothing in it is seen.
            return false;
        }
        let Some(window) = self.registry.windows.get(&window_id) else {
            // When: the window closed, nothing in it is seen.
            return false;
        };
        // A platform that cannot tell answers `None`, read as not minimized.
        let minimized = window.window.as_ref().and_then(|native| native.is_minimized());
        if window_hidden(window.redraw.native_occluded, window.redraw.backend_occluded, minimized) {
            // When: the window is covered or minimized, nothing in it is seen.
            return false;
        }
        let Some(pane_id) = pane else {
            // When: no pane is named, the active tab of a focused, shown window is seen.
            return true;
        };
        window.tab_states.get(window.tabs.active_index()).is_some_and(|tab| {
            let zoomed_away = tab.tree.zoomed_pane_id().is_some_and(|zoomed| zoomed != pane_id);
            tab.active_pane == pane_id && tab.tree.contains_pane(pane_id) && !zoomed_away
        })
    }

    /// Tell every tab bar whether the user sees its active tab now; a bar that comes into view
    /// visits its active tab (rule 1, A14).
    pub(super) fn settle_tab_visibility(&mut self) {
        let seen: Vec<(WindowId, bool)> = self
            .registry
            .windows
            .keys()
            .map(|window_id| (*window_id, self.visible(*window_id, None)))
            .collect();
        for (window_id, seen) in seen {
            if let Some(window) = self.registry.windows.get_mut(&window_id) {
                window.tabs.set_seen(seen);
            }
        }
    }

    /// Record each tab that newly needs the user as its window's newest mark, after every stored
    /// report and every dispatch (a visit or key may expose a blocked record under an
    /// acknowledged one), while the applied sources list `needs_you`. A tab that already needed
    /// the user is not new, whichever of its panes reports; one that stopped and needs it again
    /// is, and a tab moved to another window is not. The record follows either way, so a later
    /// change of the sources never replays old news.
    pub(super) fn record_needs_you(&mut self) {
        let listed = self.needs_you_listed();
        let known = std::mem::take(&mut self.status_line.needs_you_tabs);
        let mut now = Vec::new();
        for window in self.registry.windows.values_mut() {
            let tabs = window.tab_states.iter().zip(window.tabs.tabs());
            let needing: Vec<sonicterm_ui::tabs::TabId> = tabs
                .filter(|(state, _)| tab_needs_you(&state.tree.leaves(), &window.panes))
                .map(|(_, tab)| tab.id)
                .collect();
            for tab in needing.iter().filter(|tab| listed && !known.contains(tab)) {
                // A tab newly needs the user: it is the newest mark of the window holding it.
                if let Some(index) = window.tabs.index_of(*tab) {
                    window.tabs.note_needs_you(index);
                }
            }
            now.extend(needing);
        }
        self.status_line.needs_you_tabs = now;
    }

    /// Ask the window holding `pane_id` for a frame, so its tab markers are read again.
    pub(super) fn redraw_window_of_pane(&self, pane_id: u64) {
        if let Some(window) =
            self.registry.window_of_pane(pane_id).and_then(|id| self.registry.windows.get(&id))
        {
            window.request_window_redraw();
        }
    }

    /// Settle what one dispatched event changed: tab visits and the frontmost window's focused
    /// pane. A focus move (a split, a tab or a closed pane) is acknowledged on the event that made
    /// it, so a pane focused and left again before the next redraw still sees its records end.
    pub(super) fn after_dispatch(&mut self) {
        // What the user sees changed first, so a window that came forward visits its tab.
        self.settle_tab_visibility();
        self.acknowledge_tab_activations();
        // A tab switch, split move, closed pane or moved tab in the keyboard window is reported once.
        self.settle_focus_reports();
        // Only the keyboard window has a focused pane; others lost theirs on their blur.
        if let Some(win_id) = self.keyboard_window() {
            self.acknowledge_focused_status_in(win_id);
        }
        // A visit or key may have exposed a blocked record under an acknowledged one.
        self.record_needs_you();
        // A source left out lets its unheard marks go at once, in every window, whether or not
        // a reader listens (rule 3), so listing it again never brings them back.
        self.let_go_unlisted_everywhere();
        // A connect summary with nothing left to sum up ends now, before a later mark could
        // fold into it: that mark is news, said on its own.
        self.end_empty_summaries();
        self.note_waits_at_dispatch();
    }

    /// Acknowledge focus in window `win_id`: after an event, and before its markers are read for a
    /// frame.
    pub(super) fn acknowledge_focused_status_in(&mut self, win_id: WindowId) {
        // Seen follows the one visible() test (S1): the active pane of a visible tab, never in a
        // window recorded for commands without taking focus, nor in a covered or minimized one.
        let active = self.registry.windows.get(&win_id).and_then(|window| {
            window.tab_states.get(window.tabs.active_index()).map(|tab| tab.active_pane)
        });
        let focused = active.filter(|pane_id| self.visible(win_id, Some(*pane_id)));
        if let Some(window) = self.registry.windows.get_mut(&win_id) {
            acknowledge_focused_status(window, win_id, focused);
        }
    }
}

/// Whether nothing of a window is drawn: the platform reported it covered, the presenter found
/// its surface occluded, or it is minimized (`None` where the platform cannot tell).
pub(super) fn window_hidden(
    native_occluded: bool,
    backend_occluded: bool,
    minimized: Option<bool>,
) -> bool {
    native_occluded || backend_occluded || minimized.unwrap_or(false)
}

#[cfg(test)]
#[path = "program_state_tests.rs"]
mod program_state_tests;

#[cfg(test)]
#[path = "program_state_occasion_tests.rs"]
mod program_state_occasion_tests;

#[cfg(test)]
#[path = "program_state_status_tests.rs"]
mod program_state_status_tests;

#[cfg(test)]
#[path = "program_state_needs_you_tests.rs"]
mod program_state_needs_you_tests;

#[cfg(test)]
#[path = "program_state_marks_tests.rs"]
mod program_state_marks_tests;
