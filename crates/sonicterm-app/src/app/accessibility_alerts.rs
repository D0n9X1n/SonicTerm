//! What a connected reader hears about tab marks and jumps: one alert slot and one jump slot
//! per window, delivered with the other segments' announcements, one per flush.
//!
//! Invariant: a queued entry holds identities only — a tab id, a mark kind, the window that held
//! the tab and the tab's arrival stamp there — never words, tab numbers or mark serials.
//! Everything spoken is derived when it is said, from the tabs as they are then:
//!
//! - The alert slot holds nothing but when it began to wait. At delivery it reads the window's
//!   newest unheard mark, phrases it under the tab's number now, and hears it and every older
//!   mark of the window. It keeps its place in the oldest-first order while it is not empty.
//! - A jump holds the tab id, the kind it is about, and where that tab was. At delivery it must
//!   find the tab there with the same arrival stamp, so a tab that left, even one that came back,
//!   cancels it. It is phrased under the tab's number now and hears only that tab's mark of that
//!   kind. A newer jump replaces a waiting one. It answers a key press, so it is said before any
//!   polite announcement waiting, as soon as the alerts interval allows; an assertive one still
//!   goes first.
//! - A mark that will not be said is let go at once, for that tab and kind only: its source is
//!   left out or the alerts segment does not announce. Listing it again never replays it. An
//!   alert whose words are the alert segment's last words is heard unsaid, unless it is an agent
//!   needing the user, which is always news.
//! - The wake follows the state: whenever an unheard mark or a jump waits, the time it can be
//!   said is reported.

use std::time::{Duration, Instant};

use sonicterm_cfg::status_line::{ResolvedAccessibility, StatusSegmentId};
use sonicterm_ui::tabs::{MarkKind, TabId};
use winit::window::WindowId;

use super::{Announcement, App, WindowAccessibility, ANNOUNCE_SPACING};

/// A jump waiting to say where focus went: who it names and where, nothing it will say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QueuedJump {
    /// The window that held the tab when the jump went there.
    pub(crate) holder: WindowId,
    /// The tab.
    pub(crate) tab: TabId,
    /// The tab's arrival stamp in `holder` then; another means it left and came back.
    pub(crate) arrival: u64,
    /// Why it needs the user.
    pub(crate) kind: MarkKind,
}

/// One window's alert and jump slots.
#[derive(Debug, Default)]
pub(crate) struct AlertSlots {
    /// The jump waiting to be said, at most one.
    pub(crate) jump: Option<QueuedJump>,
    /// When the alert slot began to wait, while an unheard mark the jump does not name waits.
    pub(crate) waiting_since: Option<Instant>,
}

/// Which waiting announcement is delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    /// The queued transition at this index.
    Queued(usize),
    /// The alert slot.
    Alert,
    /// The jump slot.
    Jump,
}

/// A waiting announcement: its rank (assertive first, then a jump, then oldest first), when it
/// can be said, and which one it is.
type Candidate = ((bool, bool, Option<Instant>), Instant, Due);

impl App {
    /// Whether `kind` marks are announced under the applied sources.
    fn source_listed(&self, kind: MarkKind) -> bool {
        let sources = self.status_line_alert_sources();
        match kind {
            MarkKind::Bell => sources.bell,
            MarkKind::Notify => sources.notify,
            MarkKind::Finished(_) => sources.finished,
            MarkKind::NeedsYou => sources.needs_you,
        }
    }

    /// The words for a `kind` mark on tab `tab` of `window_id`, under the tab's number now;
    /// `None` once the window no longer holds the tab.
    fn phrase_now(&self, window_id: WindowId, tab: TabId, kind: MarkKind) -> Option<String> {
        let index = self.registry.windows.get(&window_id)?.tabs.index_of(tab)?;
        Some(self.alert_phrase(index + 1, kind))
    }

    /// Whether `jump` still names a tab where it went: the holder has it, with the same arrival.
    fn jump_current(&self, jump: &QueuedJump) -> bool {
        self.registry
            .windows
            .get(&jump.holder)
            .and_then(|window| window.tabs.arrival_of(jump.tab))
            .is_some_and(|arrival| arrival == jump.arrival)
    }

    /// On a reader's first flush in a spare, the marks made before it connected are not news.
    pub(super) fn hear_baseline(&mut self, window_id: WindowId) {
        let connected = self.accessibility.get(&window_id).map_or(0, |state| state.baseline_serial);
        if let Some(window) = self.registry.windows.get_mut(&window_id) {
            window.tabs.hear_marks_through(connected);
        }
    }

    /// The newest unheard mark of `window_id` the alert slot would say: the jump says its own.
    fn slot_mark(&self, window_id: WindowId) -> Option<(u64, TabId, MarkKind)> {
        let unheard = self.registry.windows.get(&window_id)?.tabs.newest_unheard_mark();
        let jump = self.accessibility.get(&window_id).and_then(|state| state.alerts.jump);
        unheard.filter(|(_, tab, kind)| {
            jump.is_none_or(|jump| !(jump.tab == *tab && same_kind(jump.kind, *kind)))
        })
    }

    /// Bring `window_id`'s alert and jump slots up to date: let go the marks that will not be
    /// said, drop a jump whose tab left, and start or end the alert slot's wait.
    pub(super) fn prepare_alerts(
        &mut self,
        window_id: WindowId,
        settings: &ResolvedAccessibility,
        now: Instant,
    ) {
        let announcing = settings.announce.contains(&StatusSegmentId::Alerts);
        let unlisted: Vec<(TabId, MarkKind, u64)> =
            self.registry.windows.get(&window_id).map_or_else(Vec::new, |window| {
                window
                    .tabs
                    .tabs()
                    .iter()
                    .flat_map(|tab| tab.kind_marks().all().map(move |mark| (tab.id, mark)))
                    .filter(|(_, mark)| !mark.heard)
                    .filter(|(_, mark)| !announcing || !self.source_listed(mark.kind))
                    .map(|(tab, mark)| (tab, mark.kind, mark.serial))
                    .collect()
            });
        if let Some(window) = self.registry.windows.get_mut(&window_id) {
            for (tab, kind, serial) in unlisted {
                window.tabs.hear_tab_kind(tab, kind, serial);
            }
        }
        let stale = self
            .accessibility
            .get(&window_id)
            .and_then(|state| state.alerts.jump)
            .is_some_and(|jump| !announcing || !self.jump_current(&jump));
        if stale {
            // A jump whose tab left the window it named, or came back to it, is not said; the
            // mark it named is the alert slot's again.
            if let Some(state) = self.accessibility.get_mut(&window_id) {
                state.alerts.jump = None;
            }
        }
        let waiting = self.slot_mark(window_id).is_some();
        let Some(state) = self.accessibility.get_mut(&window_id) else {
            // When: `accessibility` has no `window_id` entry, there are no slots.
            return;
        };
        state.alerts.waiting_since = waiting.then(|| state.alerts.waiting_since.unwrap_or(now));
    }

    /// Every announcement of `window_id` waiting to be said.
    fn candidates(
        &self,
        window_id: WindowId,
        settings: &ResolvedAccessibility,
        now: Instant,
    ) -> Vec<Candidate> {
        let Some(state) = self.accessibility.get(&window_id) else {
            // When: `accessibility` has no `window_id` entry, nothing waits.
            return Vec::new();
        };
        let interval = Duration::from_millis(settings.announce_min_interval_ms);
        let mut waiting: Vec<Candidate> = state
            .queue
            .iter()
            .enumerate()
            .filter(|(_, pending)| settings.announce.contains(&pending.id))
            .map(|(index, pending)| {
                let at = ready_at(state, pending.id, pending.queued_at, interval);
                ((!pending.assertive, true, Some(pending.queued_at)), at, Due::Queued(index))
            })
            .collect();
        let alerts = StatusSegmentId::Alerts;
        if let Some(since) = state.alerts.waiting_since {
            let at = ready_at(state, alerts, since, interval);
            waiting.push(((true, true, Some(since)), at, Due::Alert));
        }
        if state.alerts.jump.is_some() {
            // A jump has no age of its own: it is ready once the alerts interval allows.
            waiting.push(((true, false, None), ready_at(state, alerts, now, interval), Due::Jump));
        }
        waiting
    }

    /// Put the most urgent ready announcement of `window_id` on its node, assertive before
    /// polite and then oldest first, one per flush so a later one never overwrites it unheard.
    /// Returns when the next waiting one can be said.
    pub(super) fn deliver_announcement(
        &mut self,
        window_id: WindowId,
        settings: &ResolvedAccessibility,
        now: Instant,
    ) -> Option<Instant> {
        let next = self
            .candidates(window_id, settings, now)
            .into_iter()
            .filter(|(_, at, _)| *at <= now)
            .min_by_key(|(rank, _, _)| *rank);
        if let Some((_, _, due)) = next {
            self.deliver(window_id, due, now);
            self.prepare_alerts(window_id, settings, now);
        }
        self.candidates(window_id, settings, now).into_iter().map(|(_, at, _)| at).min()
    }

    /// Say `due` now, derived from the tabs as they are, and hear what it said.
    fn deliver(&mut self, window_id: WindowId, due: Due, now: Instant) {
        match due {
            Due::Queued(index) => {
                if let Some(state) = self.accessibility.get_mut(&window_id) {
                    let pending = state.queue.remove(index);
                    state.say(pending.id, pending.text, pending.assertive, now);
                }
            }
            Due::Alert => {
                // When: `due` is the alert slot, the window's newest unheard mark is said now.
                let mark = self.slot_mark(window_id);
                if let Some(state) = self.accessibility.get_mut(&window_id) {
                    state.alerts.waiting_since = None;
                }
                let Some((serial, tab, kind)) = mark else {
                    // When: `mark` is None, the mark was heard or its tab left; nothing is said.
                    return;
                };
                let text = self.phrase_now(window_id, tab, kind);
                if let (Some(text), Some(state)) = (text, self.accessibility.get_mut(&window_id)) {
                    let last = state.announced.get(&StatusSegmentId::Alerts).map(|(_, said)| said);
                    if kind == MarkKind::NeedsYou || last != Some(&text) {
                        // Words that echo the last alert are heard unsaid; a request is news.
                        state.say(StatusSegmentId::Alerts, text, false, now);
                    }
                }
                if let Some(window) = self.registry.windows.get_mut(&window_id) {
                    window.tabs.hear_marks_through(serial);
                }
            }
            Due::Jump => {
                // When: `due` is the jump, the tab it named is said under its number now.
                let jump = self
                    .accessibility
                    .get_mut(&window_id)
                    .and_then(|state| state.alerts.jump.take());
                let Some(jump) = jump.filter(|jump| self.jump_current(jump)) else {
                    // When: the jump's tab left the window it named, nothing is said.
                    return;
                };
                let text = self.phrase_now(jump.holder, jump.tab, jump.kind);
                if let (Some(text), Some(state)) = (text, self.accessibility.get_mut(&window_id)) {
                    state.say(StatusSegmentId::Alerts, text, false, now);
                }
                let mark = self
                    .registry
                    .windows
                    .get(&jump.holder)
                    .and_then(|window| window.tabs.mark_of_kind(jump.tab, jump.kind));
                if let (Some(mark), Some(window)) =
                    (mark, self.registry.windows.get_mut(&jump.holder))
                {
                    window.tabs.hear_tab_kind(jump.tab, jump.kind, mark.serial);
                }
            }
        }
    }

    /// Tell a connected reader that focus went to tab number `tab` of `target` for `kind`: the
    /// reader of `target`, else that of `source`, where the key was pressed. It is said even if
    /// repeated and whatever the passive sources list; once said it hears that tab's mark of that
    /// kind, and only that one. It is dropped if the tab leaves first.
    pub(in crate::app) fn announce_jump(
        &mut self,
        (source, target): (WindowId, WindowId),
        tab: usize,
        kind: MarkKind,
    ) {
        if !self.status_accessibility().announce.contains(&StatusSegmentId::Alerts) {
            // When: the alerts segment does not announce, a jump is not said either.
            return;
        }
        let listening =
            |id: &WindowId| self.accessibility.get(id).is_some_and(|state| state.active);
        let Some(window_id) = [target, source].into_iter().find(listening) else {
            // When: `find(listening)` finds no window, neither `target` nor `source` has a reader.
            return;
        };
        let named = self.registry.windows.get(&target).and_then(|window| {
            let id = window.tabs.tabs().get(tab.wrapping_sub(1))?.id;
            Some((id, window.tabs.arrival_of(id)?))
        });
        let Some((id, arrival)) = named else {
            // When: `named` is None, the target has no such tab.
            return;
        };
        if let Some(state) = self.accessibility.get_mut(&window_id) {
            state.alerts.jump = Some(QueuedJump { holder: target, tab: id, arrival, kind });
        }
    }
}

impl WindowAccessibility {
    /// Put `text` on the announcement node for segment `id` now.
    pub(super) fn say(&mut self, id: StatusSegmentId, text: String, assertive: bool, now: Instant) {
        self.announced.insert(id, (now, text.clone()));
        self.last_delivery = Some(now);
        self.delivered += 1;
        self.announcement = Some(Announcement { text, assertive, serial: self.delivered });
    }
}

/// When an `id` announcement queued at `queued_at` may be said: after `id`'s interval since it
/// last spoke, and the spacing since any delivery.
pub(super) fn ready_at(
    state: &WindowAccessibility,
    id: StatusSegmentId,
    queued_at: Instant,
    interval: Duration,
) -> Instant {
    let segment =
        state.announced.get(&id).map_or(queued_at, |(at, _)| (*at + interval).max(queued_at));
    state.last_delivery.map_or(segment, |last| segment.max(last + ANNOUNCE_SPACING))
}

/// Whether `left` and `right` are the same kind, a finish of any duration matching a finish.
fn same_kind(left: MarkKind, right: MarkKind) -> bool {
    std::mem::discriminant(&left) == std::mem::discriminant(&right)
}

#[cfg(test)]
#[path = "accessibility_alerts_tests.rs"]
mod accessibility_alerts_tests;
