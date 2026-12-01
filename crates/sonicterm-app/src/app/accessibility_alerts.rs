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
    /// The window the key was pressed in.
    pub(crate) source: WindowId,
    /// The window that held the tab when the jump went there.
    pub(crate) holder: WindowId,
    /// The tab.
    pub(crate) tab: TabId,
    /// The tab's arrival stamp in `holder` then; another means it left and came back.
    pub(crate) arrival: u64,
    /// Why it needs the user.
    pub(crate) kind: MarkKind,
    /// A cross-window jump whose window never took focus: said in the window the key was pressed
    /// in as "Could not bring the window forward", never as the normal jump words.
    pub(crate) not_forward: bool,
}

/// One window's alert and jump slots.
#[derive(Debug, Default)]
pub(crate) struct AlertSlots {
    /// The jump waiting to be said, at most one.
    pub(crate) jump: Option<QueuedJump>,
    /// When the alert slot began to wait, while an unheard mark the jump does not name waits.
    pub(crate) waiting_since: Option<Instant>,
    /// The alert slot's place among waits that began at the same instant.
    pub(crate) waiting_stamp: u64,
    /// The connect summary waiting to be said, from the reader's connection.
    pub(crate) summary: Option<SummaryWait>,
    /// Set from the reader's connection until the flush that sends its first tree is over. A
    /// reader takes that tree in without a live change, so nothing is said in it: the summary and
    /// a jump due then wait for the flush after it (rule 9a).
    pub(crate) first_tree: bool,
}

/// A reader's connect summary: every unheard mark the window holds, said once after the first
/// tree.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SummaryWait {
    /// When the reader connected: the summary's place among the oldest waiting.
    pub(crate) since: Instant,
    /// Its place among waits that began at the same instant.
    pub(crate) stamp: u64,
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
    /// The connect summary.
    Summary,
}

/// A waiting announcement: its rank (assertive first, then a jump, then oldest first), when it
/// can be said, and which one it is.
type Candidate = ((bool, bool, Option<(Instant, u64)>), Instant, Due);

impl App {
    /// The words for a `kind` mark on tab `tab` of `window_id`, under the tab's number now;
    /// `None` once the window no longer holds the tab.
    fn phrase_now(&self, window_id: WindowId, tab: TabId, kind: MarkKind) -> Option<String> {
        let index = self.registry.windows.get(&window_id)?.tabs.index_of(tab)?;
        Some(self.alert_phrase(index + 1, kind))
    }

    /// The fallback words for a cross-window jump to tab `tab` of `window_id` whose window never
    /// took focus, under the tab's number now.
    fn not_forward_phrase_now(
        &self,
        window_id: WindowId,
        tab: TabId,
        kind: MarkKind,
    ) -> Option<String> {
        let index = self.registry.windows.get(&window_id)?.tabs.index_of(tab)?;
        let number = (index + 1).to_string();
        let source = self.alert_kind_words(kind);
        Some(self.i18n.t_args(
            "status-spoken-alert-not-forward",
            Some(&[("tab", number.as_str()), ("sources", source.as_str())]),
        ))
    }

    /// Whether `jump` still names a tab where it went: the holder has it, with the same arrival.
    fn jump_current(&self, jump: &QueuedJump) -> bool {
        self.registry
            .windows
            .get(&jump.holder)
            .and_then(|window| window.tabs.arrival_of(jump.tab))
            .is_some_and(|arrival| arrival == jump.arrival)
    }

    /// The newest unheard mark of `window_id` the alert slot would say: any but the one a waiting
    /// jump names, which the jump says.
    /// Only marks made after the reader connected are news; while the connect summary waits,
    /// they fold into it and the slot says nothing.
    fn slot_mark(&self, window_id: WindowId) -> Option<(u64, TabId, MarkKind)> {
        let state = self.accessibility.get(&window_id)?;
        if state.alerts.summary.is_some() {
            // When: the connect summary waits, every unheard mark is said in it.
            return None;
        }
        let skip = state
            .alerts
            .jump
            .filter(|jump| jump.holder == window_id)
            .map(|jump| (jump.tab, jump.kind));
        let after = state.baseline_serial;
        self.registry.windows.get(&window_id)?.tabs.newest_unheard_except(skip, after)
    }

    /// The connect summary of `window_id` as it would be said now: the window's unheard
    /// marks oldest first, the first four by tab and kind, then how many more. `None` with no
    /// unheard mark.
    fn summary_now(&self, window_id: WindowId) -> Option<String> {
        let marks = self.registry.windows.get(&window_id)?.tabs.unheard_marks_oldest_first();
        if marks.is_empty() {
            // When: `marks` is empty, there is nothing to sum up.
            return None;
        }
        let entries: Vec<String> = marks
            .iter()
            .take(SUMMARY_NAMED)
            .map(|(_, index, kind)| {
                let tab = (index + 1).to_string();
                let source = self.alert_kind_words(*kind);
                self.i18n.t_args(
                    "status-spoken-alert-summary-entry",
                    Some(&[("tab", tab.as_str()), ("sources", source.as_str())]),
                )
            })
            .collect();
        let separator = self.i18n.translate("status-spoken-alert-summary-separator");
        let mut text = self.i18n.t_args(
            "status-spoken-alert-summary",
            Some(&[("entries", entries.join(&separator).as_str())]),
        );
        let more = marks.len().saturating_sub(SUMMARY_NAMED);
        if more > 0 {
            let count = more.to_string();
            text.push(' ');
            text.push_str(
                &self
                    .i18n
                    .t_args("status-spoken-alert-summary-more", Some(&[("count", count.as_str())])),
            );
        }
        Some(text)
    }

    /// Let go, unsaid, every unheard mark of a source that is no longer listed, in every window,
    /// whether or not it has a reader: listing the source again never replays it.
    pub(in crate::app) fn let_go_unlisted_everywhere(&mut self) {
        let sources = self.status_line_alert_sources();
        let listed = |kind: MarkKind| match kind {
            MarkKind::Bell => sources.bell,
            MarkKind::Notify => sources.notify,
            MarkKind::Finished(_) => sources.finished,
            MarkKind::NeedsYou => sources.needs_you,
        };
        // A source left out since the last pass also draws nothing: its drawn marks clear once,
        // so a jump never follows a mark the user can no longer see.
        let before = self.focus_report.drawn_sources.replace(sources);
        let dropped = |kind: MarkKind| {
            let was = before.is_none_or(|before| match kind {
                MarkKind::Bell => before.bell,
                MarkKind::Notify => before.notify,
                MarkKind::Finished(_) => before.finished,
                MarkKind::NeedsYou => before.needs_you,
            });
            !was || listed(kind)
        };
        for window in self.registry.windows.values_mut() {
            window.tabs.let_go_unlisted(listed);
            if before != Some(sources) {
                window.tabs.clear_unlisted_marks(dropped);
            }
        }
    }

    /// End, unsaid, the connect summary of every window that holds no unheard mark. A warm spare
    /// has no tab bar yet, so its summary waits for the bar it is promoted with (rule 9a).
    pub(in crate::app) fn end_empty_summaries(&mut self) {
        let Self { registry, accessibility, .. } = self;
        for (window_id, state) in accessibility.iter_mut() {
            let empty = registry
                .windows
                .get(window_id)
                .is_some_and(|window| window.tabs.unheard_marks_oldest_first().is_empty());
            if empty {
                state.alerts.summary = None;
            }
        }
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
        self.let_go_unlisted_everywhere();
        if !announcing {
            // The alerts segment does not announce, so this window's marks are let go unsaid.
            if let Some(window) = self.registry.windows.get_mut(&window_id) {
                window.tabs.let_go_unlisted(|_| false);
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
        let unheard = self
            .registry
            .windows
            .get(&window_id)
            .is_some_and(|window| !window.tabs.unheard_marks_oldest_first().is_empty());
        if !unheard || !announcing {
            // A window with no unheard mark has nothing to sum up: its summary ends unsaid.
            if let Some(state) = self.accessibility.get_mut(&window_id) {
                state.alerts.summary = None;
            }
        }
        self.start_alert_wait(window_id, now);
    }

    /// Start `window_id`'s alert wait at `now` unless it already waits, or end it once no unheard
    /// news mark waits: the dispatch that made its first waiting mark starts it, a later flush
    /// keeps that start, and a mark made after the wait ended starts a fresh one (rules 15 and 16,
    /// A19).
    pub(super) fn start_alert_wait(&mut self, window_id: WindowId, now: Instant) {
        let oldest = self.oldest_waiting_mark(window_id);
        let Some(state) = self.accessibility.get_mut(&window_id) else {
            // When: `accessibility` has no `window_id` entry, there are no slots.
            return;
        };
        if oldest.is_none() {
            // No unheard news mark waits any more, so the alert slot's wait ends and a later mark
            // starts a fresh one (A19).
            state.alerts.waiting_since = None;
        } else if state.alerts.waiting_since.is_none() {
            // When: no `waiting_since` yet, a new wait begins here, after any wait already begun,
            // even for a mark made earlier in another window (rules 15 and 16).
            state.alerts.waiting_since = Some(now);
            state.alerts.waiting_stamp = sonicterm_ui::tabs::next_wait_stamp();
        }
    }

    /// The serial of `window_id`'s oldest unheard news mark, the one a waiting jump names
    /// included: the alert slot keeps its place while any of them waits (rule 16, A19). `None`
    /// while the connect summary waits, as every mark is said in it.
    fn oldest_waiting_mark(&self, window_id: WindowId) -> Option<u64> {
        let state = self.accessibility.get(&window_id)?;
        if state.alerts.summary.is_some() {
            // When: the connect summary waits, the alert slot does not.
            return None;
        }
        let after = state.baseline_serial;
        let tabs = &self.registry.windows.get(&window_id)?.tabs;
        tabs.unheard_marks_oldest_first()
            .into_iter()
            .map(|(serial, _, _)| serial)
            .find(|serial| *serial > after)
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
                let place = Some((pending.queued_at, pending.stamp));
                ((!pending.assertive, true, place), at, Due::Queued(index))
            })
            .collect();
        let alerts = StatusSegmentId::Alerts;
        // The slot keeps its place while a jump names its only mark, but has nothing to say then.
        let since = state.alerts.waiting_since.filter(|_| self.slot_mark(window_id).is_some());
        if let Some(since) = since {
            let at = ready_at(state, alerts, since, interval);
            waiting.push(((true, true, Some((since, state.alerts.waiting_stamp))), at, Due::Alert));
        }
        if state.alerts.jump.is_some() {
            // A jump has no age of its own: it is ready once the alerts interval allows.
            waiting.push(((true, false, None), ready_at(state, alerts, now, interval), Due::Jump));
        }
        if let Some(summary) = state.alerts.summary {
            // The summary waits for spacing only, never the alerts interval, from the connection.
            let spaced = state
                .last_delivery
                .map_or(summary.since, |last| (last + ANNOUNCE_SPACING).max(summary.since));
            waiting.push((
                (true, true, Some((summary.since, summary.stamp))),
                spaced,
                Due::Summary,
            ));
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
        // Nothing is said in the first tree (rule 9a): what is due waits for the flush after it,
        // ranked as usual, so a jump comes before the summary.
        let held = self.accessibility.get(&window_id).is_some_and(|state| state.alerts.first_tree);
        // One that says nothing, an echo heard unsaid (A4), leaves the delivery to the next ready
        // one (rule 15); each is tried at most once.
        let mut tried: Vec<Due> = Vec::new();
        loop {
            let next = self
                .candidates(window_id, settings, now)
                .into_iter()
                .filter(|(_, at, _)| *at <= now && !held)
                .filter(|(_, _, due)| !tried.contains(due))
                .min_by_key(|(rank, _, _)| *rank);
            let Some((_, _, due)) = next else {
                // When: `next` is None, nothing more is ready in this delivery.
                break;
            };
            let before = self.accessibility.get(&window_id).map(|state| state.delivered);
            self.deliver(window_id, due, now);
            self.prepare_alerts(window_id, settings, now);
            if self.accessibility.get(&window_id).map(|state| state.delivered) != before {
                // When: `delivered` moved, this delivery said its one announcement.
                break;
            }
            tried.push(due);
        }
        if let Some(state) = self.accessibility.get_mut(&window_id) {
            // The flush that sent the first tree is over; what waited may be said next.
            state.alerts.first_tree = false;
        }
        self.candidates(window_id, settings, now).into_iter().map(|(_, at, _)| at).min()
    }

    /// Flush each of `watched`, in the order they opened, and return each one's wake. A window
    /// that spoke may have heard marks the windows flushed before it waited to say, so their wakes
    /// are read again, without saying anything (rule 18).
    pub(super) fn flush_windows_in_order(
        &mut self,
        watched: &[WindowId],
        now: Instant,
    ) -> Vec<Option<Instant>> {
        let delivered =
            |app: &Self| -> u64 { app.accessibility.values().map(|state| state.delivered).sum() };
        let mut wakes = Vec::with_capacity(watched.len());
        let mut last_said = 0;
        for (index, window_id) in watched.iter().enumerate() {
            let before = delivered(self);
            wakes.push(self.flush_window_accessibility(*window_id, now));
            if delivered(self) != before {
                // This window said something, which may hear what earlier windows wait to say.
                last_said = index;
            }
        }
        let settings = self.status_accessibility().clone();
        for (index, window_id) in watched.iter().enumerate().take(last_said) {
            if wakes[index].is_some() {
                // Its wake is read again, as what it waited for may have been heard since.
                wakes[index] = self.pending_wake(*window_id, &settings, now);
            }
        }
        wakes
    }

    /// When `window_id` can next say what still waits, read without saying anything.
    pub(super) fn pending_wake(
        &self,
        window_id: WindowId,
        settings: &ResolvedAccessibility,
        now: Instant,
    ) -> Option<Instant> {
        self.candidates(window_id, settings, now).into_iter().map(|(_, at, _)| at).min()
    }

    /// Say `due` now, derived from the tabs as they are, and hear what it said.
    fn deliver(&mut self, window_id: WindowId, due: Due, now: Instant) {
        match due {
            Due::Queued(index) => {
                if let Some(state) = self.accessibility.get_mut(&window_id) {
                    let pending = state.queue.remove(index);
                    if pending.id == StatusSegmentId::Health {
                        // What the reader is told now is what a later change is measured against.
                        state.told_health = (state.health, state.health_text.clone());
                    }
                    state.say(pending.id, pending.text, pending.assertive, now);
                }
            }
            Due::Alert => {
                // When: `due` is the alert slot, the window's newest unheard mark is said now.
                let mark = self.slot_mark(window_id);
                // The slot's wait is not ended here: the pass that follows ends it once no unheard
                // mark waits, so an echo keeps the place of an older mark still waiting (rule 16).
                let Some((serial, tab, kind)) = mark else {
                    // When: `mark` is None, the mark was heard or its tab left; nothing is said.
                    return;
                };
                let text = self.phrase_now(window_id, tab, kind);
                let mut said = false;
                if let (Some(text), Some(state)) = (text, self.accessibility.get_mut(&window_id)) {
                    let last = state.announced.get(&StatusSegmentId::Alerts).map(|(_, said)| said);
                    if kind == MarkKind::NeedsYou || last != Some(&text) {
                        state.say(StatusSegmentId::Alerts, text, false, now);
                        said = true;
                    } else if let Some(turn) = state.announced.get_mut(&StatusSegmentId::Alerts) {
                        // When: `announced` holds the alerts turn, an echo still takes it (A4):
                        // its interval starts again, but spacing does not, as nothing was said.
                        turn.0 = now;
                    }
                }
                if let Some(window) = self.registry.windows.get_mut(&window_id) {
                    if said {
                        // Saying the newest mark hears it and every older mark here.
                        window.tabs.hear_marks_through(serial);
                    } else {
                        // When: not `said`, an echo is heard unsaid, that tab and kind only.
                        window.tabs.hear_tab_kind(tab, kind, serial);
                    }
                }
            }
            Due::Summary => {
                // The connect summary: every unheard mark is said and heard now.
                let text = self.summary_now(window_id);
                if let Some(state) = self.accessibility.get_mut(&window_id) {
                    state.alerts.summary = None;
                    if let Some(text) = text {
                        // Spacing only: not the alerts interval nor its last words, so the next
                        // new mark is said as usual.
                        state.say_unattributed(text, now);
                    }
                }
                if let Some(window) = self.registry.windows.get_mut(&window_id) {
                    window.tabs.hear_marks_through(sonicterm_ui::tabs::mark_serial_now());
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
                if jump.not_forward {
                    // The fallback is said: a later focus gain confirms nothing.
                    self.focus_report.awaiting_focus = None;
                }
                let text = if jump.not_forward {
                    self.not_forward_phrase_now(jump.holder, jump.tab, jump.kind)
                } else {
                    // When: not `not_forward`, the jump's own words, under the number now.
                    self.phrase_now(jump.holder, jump.tab, jump.kind)
                };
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
        let Some(id) = self
            .registry
            .windows
            .get(&target)
            .and_then(|window| window.tabs.tabs().get(tab.wrapping_sub(1)))
            .map(|tab| tab.id)
        else {
            // When: the target has no tab number `tab`, nothing is said.
            return;
        };
        self.announce_jump_to((source, target), id, kind);
    }

    /// As [`Self::announce_jump`], naming the tab by id: a cross-window jump confirmed by focus
    /// names the tab it went to, wherever that tab is numbered now.
    pub(in crate::app) fn announce_jump_to(
        &mut self,
        (source, target): (WindowId, WindowId),
        tab: TabId,
        kind: MarkKind,
    ) {
        // One jump waits across every window (A9): a newer one replaces it wherever it waits,
        // even one that nobody will hear.
        self.drop_waiting_jumps();
        if !self.status_accessibility().announce.contains(&StatusSegmentId::Alerts) {
            // When: the alerts segment does not announce, a jump is not said either.
            return;
        }
        let Some(arrival) =
            self.registry.windows.get(&target).and_then(|window| window.tabs.arrival_of(tab))
        else {
            // When: `target` no longer holds `tab`, nothing is said.
            return;
        };
        let jump = QueuedJump { source, holder: target, tab, arrival, kind, not_forward: false };
        self.place_jump(jump);
    }

    /// Put `jump` in the slot of the window whose reader says it now (A10: the target's, else the
    /// pressed window's; a fallback only the pressed window's), or drop it when neither listens.
    fn place_jump(&mut self, jump: QueuedJump) -> bool {
        let listening =
            |id: &WindowId| self.accessibility.get(id).is_some_and(|state| state.active);
        // A fallback is said only where the key was pressed; a jump, first where it went.
        let mut speakers = vec![jump.source];
        if !jump.not_forward {
            speakers.insert(0, jump.holder);
        }
        let Some(window_id) = speakers.into_iter().find(listening) else {
            // When: `find(listening)` finds none of `speakers`, a jump stays pending for a reader
            // that connects before delivery (A9, A10); a fallback is not kept.
            if !jump.not_forward {
                self.focus_report.parked = Some(jump);
            }
            return false;
        };
        if let Some(state) = self.accessibility.get_mut(&window_id) {
            state.alerts.jump = Some(jump);
        }
        true
    }

    /// Put a jump that was waiting back in the slot of the window that says it now.
    pub(super) fn place_waiting_jump(&mut self, jump: QueuedJump) {
        if !self.place_jump(jump) && jump.not_forward {
            // Nobody may say the fallback any more, so it is dropped with its wait.
            self.focus_report.awaiting_focus = None;
        }
    }

    /// Before a flush, move the waiting jump to the window that says it now: readers may have
    /// connected or gone since it was queued (A10).
    pub(super) fn rehome_waiting_jump(&mut self) {
        let jump = self.accessibility.values_mut().find_map(|state| state.alerts.jump.take());
        if let Some(jump) = jump.or_else(|| self.focus_report.parked.take()) {
            self.place_waiting_jump(jump);
        }
    }

    /// Forget `window_id`'s accessibility state as the window closes. A jump its reader was to
    /// say goes to the other window that may say it, as when the reader leaves (A10); it is
    /// dropped only once its tab leaves the window it named (rule 12).
    pub(in crate::app) fn forget_window_accessibility(&mut self, window_id: WindowId) {
        let jump = self.accessibility.remove(&window_id).and_then(|state| state.alerts.jump);
        if let Some(jump) = jump {
            self.place_waiting_jump(jump);
        }
    }

    /// Drop every jump waiting to be said, in every window, and a cross-window one awaiting focus.
    pub(in crate::app) fn drop_waiting_jumps(&mut self) {
        for state in self.accessibility.values_mut() {
            state.alerts.jump = None;
        }
        self.focus_report.parked = None;
        self.focus_report.awaiting_focus = None;
    }

    /// A cross-window jump from `source` to tab `tab` of `target` whose window did not take focus
    /// in time: the reader of `source`, where the key was pressed, hears that it could not be
    /// brought forward, under the tab's number then. With no reader there, nothing is said.
    pub(in crate::app) fn announce_not_forward(
        &mut self,
        (source, target): (WindowId, WindowId),
        tab: TabId,
        arrival: u64,
        kind: MarkKind,
    ) -> bool {
        if !self.status_accessibility().announce.contains(&StatusSegmentId::Alerts) {
            // When: the alerts segment does not announce, the fallback is not said either.
            return false;
        }
        // The awaited jump stays, so a focus gain at the deadline can still confirm it.
        for state in self.accessibility.values_mut() {
            state.alerts.jump = None;
        }
        self.place_jump(QueuedJump {
            source,
            holder: target,
            tab,
            arrival,
            kind,
            not_forward: true,
        })
    }
}

impl WindowAccessibility {
    /// Put `text` on the announcement node for segment `id` now.
    pub(super) fn say(&mut self, id: StatusSegmentId, text: String, assertive: bool, now: Instant) {
        self.announced.insert(id, (now, text.clone()));
        self.say_unattributed(text, now);
        if let Some(announcement) = self.announcement.as_mut() {
            announcement.assertive = assertive;
        }
    }

    /// Put polite `text` on the announcement node now, under spacing, as no segment's words.
    pub(super) fn say_unattributed(&mut self, text: String, now: Instant) {
        self.last_delivery = Some(now);
        self.delivered += 1;
        self.announcement = Some(Announcement { text, assertive: false, serial: self.delivered });
    }
}

/// How many marks the connect summary names before it says how many more there are.
const SUMMARY_NAMED: usize = 4;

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

#[cfg(test)]
#[path = "accessibility_alerts_tests.rs"]
mod accessibility_alerts_tests;
