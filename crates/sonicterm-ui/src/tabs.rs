//! Browser-style tab model.

use std::{
    borrow::Cow,
    hash::{Hash, Hasher},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

impl TabId {
    /// Allocate the next process-unique tab identifier.
    // Ordering: NEXT_TAB_ID uses Relaxed; ids only need uniqueness, which the
    // atomic increment alone gives, not publication of other memory.
    pub fn next() -> Self {
        Self(NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CommandStatus {
    #[default]
    Idle,
    Running(Instant),
    Done {
        exit: Option<u8>,
        until: Instant,
    },
}

impl CommandStatus {
    /// Return the next strictly future badge transition without changing this status.
    ///
    /// Inactive running commands first show their badge at six whole seconds;
    /// active running commands have no badge deadline. Done badges expire at
    /// `until` regardless of activity. Due/past or unrepresentable deadlines
    /// return `None`, so a caller never re-arms an already elapsed transition.
    #[must_use]
    pub fn next_visual_deadline(&self, now: Instant, is_active: bool) -> Option<Instant> {
        let deadline = match self {
            Self::Running(started) if !is_active => started.checked_add(Duration::from_secs(6)),
            Self::Done { until, .. } => Some(*until),
            Self::Idle | Self::Running(_) => None,
        };
        deadline.filter(|deadline| *deadline > now)
    }

    /// Short status glyph to draw on the tab, or `None` for no badge: an
    /// ellipsis once an inactive tab's command has run past five seconds, then
    /// a tick for exit `0` and a cross for any other or unrecorded exit, each
    /// shown only until its `until` deadline passes.
    pub fn badge(self, now: Instant, is_active: bool) -> Option<&'static str> {
        match self {
            Self::Running(started) if !is_active && now.duration_since(started).as_secs() > 5 => {
                Some("…")
            }
            Self::Done { exit: Some(0), until } if now < until => Some("✓"),
            Self::Done { exit: _, until } if now < until => Some("✗"),
            _ => None,
        }
    }
}

/// The program-status marker a tab draws before its title: the most urgent OSC 7501 record of
/// its panes. The bundled symbol font supplies four distinct shapes; idle draws nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusMarker {
    /// The program needs user input.
    Blocked,
    /// The program failed.
    Error,
    /// The program finished.
    Done,
    /// The program is working, independently of any reported percentage.
    Working,
}

impl StatusMarker {
    /// Octicon drawn in the semantic status slot, independent of title or progress text.
    #[must_use]
    pub const fn glyph(self) -> char {
        match self {
            Self::Blocked => '\u{F442}', // oct-comment-discussion
            Self::Error => '\u{F52F}',   // oct-x-circle
            Self::Done => '\u{F49E}',    // oct-check-circle
            Self::Working => '\u{F4E3}', // oct-hourglass
        }
    }
}

/// Activation-log entries a tab bar keeps before it reports overflow.
pub const ACTIVATION_LOG_LIMIT: usize = 64;

/// Active-tab changes since the log was last taken, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivationLog {
    /// `(before, after)` tab ids of each change.
    pub entries: Vec<(Option<TabId>, Option<TabId>)>,
    /// More than [`ACTIVATION_LOG_LIMIT`] changes happened, so `entries` is incomplete.
    pub overflowed: bool,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: TabId,
    pub title: String,
    /// The formatter's title, which the native window caption reads; never an OSC 1 name.
    pub auto_title: String,
    /// The active pane's OSC 1 name, which replaces the label's body under a user rename.
    pub icon_title: Option<String>,
    /// The pane whose title, directory, process and OSC 1 name the label was last built from;
    /// `None` for raw titles; `Some` identifies formatter-owned text eligible for icon reload.
    pub label_source_pane: Option<u64>,
    pub custom_title: Option<String>,
    pub custom_color: Option<String>,
    /// Whether this tab's current Windows foreground process requires a privilege warning.
    pub foreground_privileged: bool,
    /// The most urgent program status of the tab's panes; separate from the title.
    pub status: Option<StatusMarker>,
    pub command: CommandStatus,
    /// A program rang here since the tab was last visited; drawn as a bell, whoever lists alerts.
    pub rang: bool,
    /// Why this tab needs the user; travels with the tab when it moves to another window.
    pub marks: TabMarks,
    /// When the tab last newly got each kind of mark, which a visit does not clear; travels with it.
    pub mark_stamps: MarkStamps,
    /// Latest successful measurement of this tab's drawn content.
    measured: Option<ContentMeasure>,
    /// Measurement the tab bar lays out with. It trails `measured` while the
    /// bar is held, so a title change never moves a tab under the pointer.
    laid_out: Option<ContentMeasure>,
}

impl Tab {
    /// Build a tab with a freshly allocated id whose automatic and effective
    /// titles both start as `title`, carrying no user overrides.
    pub fn new(title: impl Into<String>) -> Self {
        let title = title.into();
        Self {
            id: TabId::next(),
            title: title.clone(),
            auto_title: title,
            icon_title: None,
            label_source_pane: None,
            custom_title: None,
            custom_color: None,
            foreground_privileged: false,
            status: None,
            command: CommandStatus::default(),
            rang: false,
            marks: TabMarks::default(),
            mark_stamps: MarkStamps::default(),
            measured: None,
            laid_out: None,
        }
    }

    /// Drawn width of this tab's content, in raster pixels, that the tab bar
    /// lays out with, or `None` before the renderer has measured it.
    #[must_use]
    pub fn content_width_px(&self) -> Option<f32> {
        self.laid_out.map(|measure| measure.width_px)
    }

    /// The label: the user's rename, else the OSC 1 name, as the body of the automatic title.
    fn refresh_effective_title(&mut self) {
        self.title = self
            .custom_title
            .as_ref()
            .or(self.icon_title.as_ref())
            .map(|body| title_with_replaced_body(&self.auto_title, body))
            .unwrap_or_else(|| self.auto_title.clone());
    }

    fn set_auto_title(&mut self, title: String) {
        self.auto_title = title;
        self.refresh_effective_title();
    }

    fn set_custom_title(&mut self, body: Option<String>) {
        self.custom_title = body;
        self.refresh_effective_title();
    }
}

/// What one tab draws in its title area: the command-status badge, the title
/// and the privilege marker. Measuring and drawing both build this value, so a
/// stored width always belongs to the text that is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabContent<'a> {
    /// Command-status badge (`…`, `✓` or `✗`) while it is shown.
    pub badge: Option<&'static str>,
    /// The effective title, including its `#N` index and process icon.
    pub title: &'a str,
    /// Whether the privilege marker is drawn before the text.
    pub privileged: bool,
    /// The program-status glyph, drawn before the bell and the command badge.
    pub status: Option<StatusMarker>,
    /// Whether the bell of an unvisited ring is drawn before the command badge.
    pub bell: bool,
}

impl<'a> TabContent<'a> {
    /// Describe what `tab` draws at `now`, given whether it is the active tab
    /// and whether the whole SonicTerm process runs elevated.
    #[must_use]
    pub fn of(tab: &'a Tab, now: Instant, is_active: bool, process_privileged: bool) -> Self {
        Self {
            badge: tab.command.clone().badge(now, is_active),
            title: &tab.title,
            privileged: process_privileged || tab.foreground_privileged,
            status: tab.status,
            bell: tab.rang,
        }
    }

    /// Byte offset of the generated status glyph in the display text, never a lookalike in the title.
    #[must_use]
    pub fn status_slot(&self) -> Option<(usize, StatusMarker)> {
        self.status.map(|marker| (0, marker))
    }

    /// The text drawn after the privilege marker: program status, bell, command badge and title.
    #[must_use]
    pub fn display_text(&self) -> Cow<'a, str> {
        if self.status.is_none() && self.badge.is_none() && !self.bell {
            // When: status, bell and badge add nothing, borrow the title without allocating.
            return Cow::Borrowed(self.title);
        }
        let mut text = String::with_capacity(self.title.len() + 16);
        if let Some(marker) = self.status {
            text.push(marker.glyph());
            text.push(' ');
        }
        if self.bell {
            text.extend([BELL_GLYPH, ' ']);
        }
        if let Some(badge) = self.badge {
            text.push_str(badge);
            text.push(' ');
        }
        text.push_str(self.title);
        Cow::Owned(text)
    }

    /// Identity of this content, so an unchanged tab is not measured again.
    #[must_use]
    pub fn key(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

/// One measurement of a tab's drawn content.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ContentMeasure {
    /// Drawn width in raster pixels.
    width_px: f32,
    /// [`TabContent::key`] of the measured content.
    content_key: u64,
    /// Identity of the font and scale the content was measured with.
    font_key: u64,
    /// Fallback epoch the content was measured in; a newer epoch may resolve a placeholder.
    fallback_epoch: u64,
}

/// What one [`TabBar::refresh_content_widths`] pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContentWidthRefresh {
    /// Tabs whose content was shaped this pass.
    pub measured: usize,
    /// Tabs whose laid-out width changed this pass.
    pub applied: usize,
    /// Tabs whose newer measurement waits for the bar to be released.
    pub held: usize,
}

/// Each tab's laid-out width and the width limits the bar was laid out with,
/// captured before a redraw measures the bar, so a redraw whose frame does not
/// present can restore the geometry still on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct LaidOutWidths {
    widths: WidthSnapshot,
    limits: Option<(f32, f32)>,
}

// The redraw owns its rollback data through presentation, even with the bar hidden.
// A single tab needs one inline record, not a separate heap allocation.
#[derive(Debug, Clone, PartialEq)]
enum WidthSnapshot {
    One((TabId, Option<ContentMeasure>)),
    List(Vec<(TabId, Option<ContentMeasure>)>),
}

#[derive(Debug, Default, Clone)]
pub struct TabBar {
    tabs: Vec<Tab>,
    /// Public Tab IDs can repeat. In that case restoration must target the first match.
    may_have_duplicate_ids: bool,
    active: usize,
    /// How many times the active tab has changed identity.
    activation: u64,
    /// Active-tab changes not yet acknowledged by the App.
    activation_log: ActivationLog,
    /// Instant of the last `refresh_content_widths` pass. The renderer
    /// judges command badges at this instant, so it draws the text it measured.
    content_measured_at: Option<Instant>,
    /// `(tab_min_width, tab_max_width)` in logical pixels, as the last
    /// `refresh_content_widths` pass laid the bar out with them; `None` until then.
    laid_out_limits: Option<(f32, f32)>,
    /// Invalidated by mark edits, visits and topology changes. The mark sequence alone misses
    /// removals, changed durations and renumbering. Empty summaries need no backing allocation.
    current_marks: std::sync::OnceLock<Vec<(usize, TabMarks)>>,
    /// Bumped by each mark a tab newly gets.
    mark_seq: u64,
    /// The tab and kind of the newest mark.
    last_mark: Option<(TabId, MarkKind)>,
}

impl TabBar {
    /// An empty tab bar, with the active index resting at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of tabs currently in the bar.
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    /// Whether the bar holds no tabs at all.
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The tabs in left-to-right bar order.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// Index of the tab the user is currently viewing.
    pub fn active_index(&self) -> usize {
        self.active
    }

    /// The tab the user is currently viewing, or `None` when the active index
    /// addresses no tab, as on an empty bar.
    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    /// Replace the automatic title of the tab with `id`. No-op if not found.
    pub fn set_title(&mut self, id: TabId, title: impl Into<String>) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.label_source_pane = None;
            tab.set_auto_title(title.into());
        }
    }

    /// Replace the automatic title of the currently-active tab. No-op if empty.
    pub fn set_active_title(&mut self, title: impl Into<String>) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.label_source_pane = None;
            tab.set_auto_title(title.into());
        }
    }

    /// Replace the active tab's automatic title and the OSC 1 name its label shows instead of the
    /// automatic body, both read from pane `source_pane`. No-op if empty.
    pub fn set_active_titles(
        &mut self,
        title: String,
        icon_title: Option<String>,
        source_pane: u64,
    ) {
        self.set_titles(self.active, title, icon_title, source_pane);
    }

    /// Replace one generated title and its OSC 1 body without activating or measuring the tab.
    pub fn set_titles(
        &mut self,
        index: usize,
        title: String,
        icon_title: Option<String>,
        source_pane: u64,
    ) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.icon_title = icon_title;
            tab.label_source_pane = Some(source_pane);
            tab.set_auto_title(title);
        }
    }

    /// The editable body of the active tab's title: the user's custom title
    /// when one is set, otherwise the displayed title with its `#N` index and
    /// any leading icon token stripped. `None` when no tab is active.
    pub fn active_title_body(&self) -> Option<String> {
        let tab = self.tabs.get(self.active)?;
        Some(tab.custom_title.clone().unwrap_or_else(|| title_body(&tab.title).to_string()))
    }

    /// Set or clear the active tab's custom title body. Whitespace-only input
    /// clears the override, so the tab falls back to its automatic title.
    pub fn set_active_custom_title(&mut self, body: impl Into<String>) {
        let Some(id) = self.tabs.get(self.active).map(|tab| tab.id) else {
            // When: self.active addresses no tab, so there is nothing to
            // retitle and the request is dropped.
            return;
        };
        self.set_custom_title(id, body);
    }

    /// Set or clear the custom title body of the tab carrying `id`, whether or
    /// not it is active. Whitespace-only input clears the override, so the tab
    /// falls back to its automatic title. Returns `false`, changing nothing,
    /// when no tab carries `id`.
    pub fn set_custom_title(&mut self, id: TabId, body: impl Into<String>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            // When: no tab carries `id` because it closed or moved, report the edit as unapplied.
            return false;
        };
        let body = body.into();
        if body.trim().is_empty() {
            // When: body.trim() leaves nothing, read as "drop my override"
            // rather than as a request for a blank title.
            tab.set_custom_title(None);
            return true;
        }
        tab.set_custom_title(Some(body));
        true
    }

    /// Update one tab's foreground-process privilege warning state.
    ///
    /// Returns whether the value changed, or `false` when `index` is absent.
    pub fn set_foreground_privileged(&mut self, index: usize, privileged: bool) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else {
            // When: `index` addresses no tab, no foreground state can be updated.
            return false;
        };
        if tab.foreground_privileged == privileged {
            // When: `tab.foreground_privileged == privileged`, the cached warning is already current.
            return false;
        }
        tab.foreground_privileged = privileged;
        true
    }

    /// Show or clear the program-status marker on tab `index`; returns whether it changed.
    pub fn set_status_marker(&mut self, index: usize, status: Option<StatusMarker>) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else {
            // When: `index` addresses no tab, there is no marker to set.
            return false;
        };
        let changed = tab.status != status;
        tab.status = status;
        changed
    }

    /// Update the active tab's foreground-process privilege warning state.
    ///
    /// Returns whether the value changed, so callers can distinguish a fresh
    /// observation from an unchanged cached one without inspecting tab fields.
    pub fn set_active_foreground_privileged(&mut self, privileged: bool) -> bool {
        self.set_foreground_privileged(self.active, privileged)
    }

    /// Give the active tab an explicit color, replacing any previous one.
    pub fn set_active_custom_color(&mut self, color: impl Into<String>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            // When: self.active addresses no tab, so there is nothing to
            // color and the request is discarded.
            return;
        };
        tab.custom_color = Some(color.into());
    }

    /// Drop the active tab's explicit color override.
    pub fn clear_active_custom_color(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            // When: self.active addresses no tab, so no override exists to
            // clear and the call does nothing.
            return;
        };
        tab.custom_color = None;
    }

    /// Give the tab carrying `id` an explicit color, whether or not it is
    /// active. Returns `false`, changing nothing, when no tab carries `id`.
    pub fn set_custom_color(&mut self, id: TabId, color: impl Into<String>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            // When: no tab carries `id` because it closed or moved, leave every color unchanged.
            return false;
        };
        tab.custom_color = Some(color.into());
        true
    }

    /// Drop the explicit color override of the tab carrying `id`. Returns
    /// `false`, changing nothing, when no tab carries `id`.
    pub fn clear_custom_color(&mut self, id: TabId) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            // When: no tab carries `id` because it closed or moved, there is no override to drop.
            return false;
        };
        tab.custom_color = None;
        true
    }

    /// The active tab's explicit color override, or `None` when it has none
    /// or no tab is active.
    pub fn active_custom_color(&self) -> Option<&str> {
        self.tabs.get(self.active)?.custom_color.as_deref()
    }

    /// Record the command status of the tab at `index`. No-op when `index` is
    /// out of range.
    pub fn set_command_status(&mut self, index: usize, status: CommandStatus) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.command = status;
        }
    }

    /// Return every tab whose `Done` deadline has passed by `now` to `Idle`,
    /// so stale success/failure badges stop being drawn.
    pub fn clear_expired_command_badges(&mut self, now: Instant) {
        for tab in &mut self.tabs {
            if matches!(tab.command, CommandStatus::Done { until, .. } if now >= until) {
                tab.command = CommandStatus::Idle;
            }
        }
    }

    /// Re-measure the tabs whose drawn content, font or scale changed, and
    /// store the widths the tab bar lays out with, together with the active
    /// `tab_min_width` and `tab_max_width`, which are never held.
    ///
    /// `measure` returns the drawn width of one tab's content in raster pixels,
    /// or `None` when it cannot shape the text; that tab keeps its last good
    /// width and is measured again on the next pass. `font_key` identifies the
    /// font and scale. While `hold` is set, a changed title, badge or privilege
    /// marker is measured but not laid out, so no tab moves under the pointer;
    /// a font or scale change, and a tab with no width yet, lay out at once.
    pub fn refresh_content_widths(
        &mut self,
        now: Instant,
        process_privileged: bool,
        font_key: u64,
        hold: bool,
        measure: impl FnMut(&TabContent<'_>) -> Option<f32>,
    ) -> ContentWidthRefresh {
        self.refresh_content_widths_at_epoch(now, process_privileged, font_key, 0, hold, measure)
    }

    /// [`Self::refresh_content_widths`] in fallback epoch `fallback_epoch`.
    ///
    /// A width measured in another epoch may hold a placeholder's advance, so it is measured
    /// again. Under `hold` the new width is held like a changed title; only a font or scale
    /// change lays out at once.
    pub fn refresh_content_widths_at_epoch(
        &mut self,
        now: Instant,
        process_privileged: bool,
        font_key: u64,
        fallback_epoch: u64,
        hold: bool,
        mut measure: impl FnMut(&TabContent<'_>) -> Option<f32>,
    ) -> ContentWidthRefresh {
        self.content_measured_at = Some(now);
        // The active limits lay the bar out with the widths below; a limit reload moves every
        // tab, so it is never held.
        self.laid_out_limits =
            Some((crate::tabbar_view::min_tab_width(), crate::tabbar_view::max_tab_width()));
        let active = self.active;
        let mut refresh = ContentWidthRefresh::default();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let content = TabContent::of(tab, now, index == active, process_privileged);
            let content_key = content.key();
            let latest = if let Some(current) = tab.measured.filter(|stored| {
                stored.content_key == content_key
                    && stored.font_key == font_key
                    && stored.fallback_epoch == fallback_epoch
            }) {
                current
            } else {
                // When: no `current` measurement matches because the content, font or
                // fallback epoch changed, so the tab is shaped again before it can be laid out.
                let Some(width_px) = measure(&content) else {
                    // When: `measure` cannot shape the text, keep the last good width and
                    // measure again on the next pass.
                    continue;
                };
                refresh.measured += 1;
                let measured = ContentMeasure { width_px, content_key, font_key, fallback_epoch };
                tab.measured = Some(measured);
                measured
            };
            if tab.laid_out == Some(latest) {
                // When: `laid_out` already equals `latest`, the drawn width is current.
                continue;
            }
            let font_changed = tab.laid_out.is_none_or(|laid_out| laid_out.font_key != font_key);
            if hold && !font_changed {
                // When: `hold` is set and the font key did not change, keep the laid-out
                // width so a title change never moves a tab under the pointer.
                refresh.held += 1;
                continue;
            }
            tab.laid_out = Some(latest);
            refresh.applied += 1;
        }
        refresh
    }

    /// Whether any tab holds a newer measurement than the one it lays out
    /// with; the first frame that does not hold the bar applies it.
    #[must_use]
    pub fn has_held_content_widths(&self) -> bool {
        self.tabs.iter().any(|tab| tab.measured != tab.laid_out)
    }

    /// Each tab's laid-out width and the bar's laid-out width limits, for a
    /// redraw to restore with [`Self::restore_laid_out_widths`] when its frame
    /// does not present.
    #[must_use]
    pub fn laid_out_widths(&self) -> LaidOutWidths {
        let widths = match self.tabs.as_slice() {
            [tab] => WidthSnapshot::One((tab.id, tab.laid_out)),
            tabs => WidthSnapshot::List(tabs.iter().map(|tab| (tab.id, tab.laid_out)).collect()),
        };
        LaidOutWidths { widths, limits: self.laid_out_limits }
    }

    /// Restore the laid-out widths and width limits `widths` captured, so
    /// hit-testing matches the bar still on screen. A tab `widths` does not name
    /// keeps its width, and every tab keeps its newest measurement for the next
    /// pass to apply.
    pub fn restore_laid_out_widths(&mut self, widths: LaidOutWidths) {
        // The current tab count may differ from the snapshot's. Both shapes must
        // follow the same identity and duplicate-ID checks.
        let records = match &widths.widths {
            WidthSnapshot::One(record) => std::slice::from_ref(record),
            WidthSnapshot::List(list) => list.as_slice(),
        };
        for (index, &(tab_id, laid_out)) in records.iter().enumerate() {
            let matches_id = |tab: &Tab| {
                #[cfg(test)]
                tabs_tests::RESTORE_CHECKS.with(|checks| checks.set(checks.get() + 1));
                tab.id == tab_id
            };
            if !self.may_have_duplicate_ids && self.tabs.get(index).is_some_and(matches_id) {
                self.tabs[index].laid_out = laid_out;
            } else if let Some(tab) = self.tabs.iter_mut().find(|tab| matches_id(tab)) {
                // When: order changed or IDs can repeat, restore the first matching tab in snapshot write order.
                tab.laid_out = laid_out;
            }
        }
        self.laid_out_limits = widths.limits;
    }

    /// `(tab_min_width, tab_max_width)` in logical pixels as the bar was last
    /// laid out with them, or `None` before its first measurement pass.
    #[must_use]
    pub fn laid_out_limits(&self) -> Option<(f32, f32)> {
        self.laid_out_limits
    }

    /// Instant of the last width measurement, or `None` before the first one.
    /// Drawing judges command badges at this instant, so a badge that appears
    /// or expires between measuring and drawing cannot outgrow its stored width.
    #[must_use]
    pub fn content_measured_at(&self) -> Option<Instant> {
        self.content_measured_at
    }

    /// How many times the active tab has changed identity.
    ///
    /// A pointer drag records this at its press, so it can tell a later tab
    /// switch, including one that came back to the same tab, from no switch.
    pub fn activation(&self) -> u64 {
        self.activation
    }

    /// Id of the active tab, if any.
    fn active_id(&self) -> Option<TabId> {
        self.active().map(|tab| tab.id)
    }

    /// Count an activation when the active tab is no longer `before`.
    fn note_activation(&mut self, before: Option<TabId>) {
        let after = self.active_id();
        if after != before {
            self.activation = self.activation.wrapping_add(1);
            if self.activation_log.entries.len() < ACTIVATION_LOG_LIMIT {
                self.activation_log.entries.push((before, after));
            } else {
                // When: the log already holds ACTIVATION_LOG_LIMIT entries, it records only overflow.
                self.activation_log.overflowed = true;
            }
        }
        // A visited tab no longer needs the user.
        let active = self.active;
        if let Some(tab) = self.tabs.get_mut(active) {
            self.current_marks.take();
            tab.marks = TabMarks::default();
            tab.rang = false;
        }
    }

    /// Take the active-tab changes since the last call, leaving the log empty.
    pub fn take_activation_log(&mut self) -> ActivationLog {
        std::mem::take(&mut self.activation_log)
    }

    /// Mark the tab at `index` with `update` unless it is the active tab. Returns whether the
    /// tab's drawn mark appeared, the only change that repaints the tab bar.
    pub fn mark(&mut self, index: usize, update: impl FnOnce(&mut TabMarks)) -> bool {
        if index == self.active {
            // When: index is the active tab, the user already sees it.
            return false;
        }
        let Some(tab) = self.tabs.get_mut(index) else {
            // When: no tab has index, there is nothing to mark.
            return false;
        };
        // The callback may unwind after a partial edit, so invalidate before calling it.
        self.current_marks.take();
        let before = tab.marks;
        update(&mut tab.marks);
        let after = tab.marks;
        // The newest mark is recorded where it is set, the most specific kind first.
        let newly = if let (None, Some(secs)) = (before.finished_secs, after.finished_secs) {
            Some(MarkKind::Finished(secs))
        } else if !before.notify && after.notify {
            // When: `notify` newly set and no finish did, the notification is the new mark.
            Some(MarkKind::Notify)
        } else if !before.bell && after.bell {
            // When: only `bell` newly set, the bell is the new mark.
            Some(MarkKind::Bell)
        } else {
            // When: neither `finished_secs`, `notify` nor `bell` newly set, nothing is recorded.
            None
        };
        if let Some(kind) = newly {
            let id = tab.id;
            tab.mark_stamps.record(before, after);
            self.mark_seq += 1;
            self.last_mark = Some((id, kind));
        }
        !before.is_marked() && after.is_marked()
    }

    /// How many marks tabs have newly got, and the tab and kind of the newest.
    pub fn last_mark(&self) -> (u64, Option<(TabId, MarkKind)>) {
        (self.mark_seq, self.last_mark)
    }

    /// Index of the tab with `id`, if the bar holds it.
    #[must_use]
    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Append `tab`, make it the active tab, renumber every `#N` prefix, and
    /// return the pushed tab's id.
    pub fn push(&mut self, tab: Tab) -> TabId {
        let before = self.active_id();
        let id = tab.id;
        self.current_marks.take();
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.note_activation(before);
        self.renumber_titles(Some((self.active, id)));
        id
    }

    /// Rewrite the `#N ` prefix of every tab's title so it matches the
    /// tab's current 1-based position in the bar. The body (icon + cwd)
    /// is preserved verbatim. This must be called after any operation
    /// that changes the tab list shape (close / insert / reorder /
    /// detach / drag-merge) so that INACTIVE tabs don't keep a stale
    /// `#N` from their previous slot — only the active tab is rebuilt
    /// from scratch each frame in the render loop.
    pub fn recompute_all_titles(&mut self) {
        self.renumber_titles(None);
    }

    fn renumber_titles(&mut self, inserted: Option<(usize, TabId)>) {
        // Only an insertion can introduce duplicate IDs. Check it during this pass
        // even for unnumbered titles; a bar of at most one tab is unique again.
        self.may_have_duplicate_ids &= self.tabs.len() > 1;
        for (tab_index, tab) in self.tabs.iter_mut().enumerate() {
            self.may_have_duplicate_ids |=
                inserted.is_some_and(|(slot, id)| slot != tab_index && tab.id == id);
            // Only rewrite tabs that already carry a `#N ` prefix —
            // leave raw user/system titles ("A", "Welcome", …) alone.
            let Some(body) = strip_index_prefix(&tab.auto_title) else {
                // When: strip_index_prefix finds no numeric head, so the title
                // is not position-numbered and keeps its text verbatim.
                continue;
            };
            let new_prefix = format!("#{}", tab_index + 1);
            let mut retitled = String::with_capacity(new_prefix.len() + body.len());
            retitled.push_str(&new_prefix);
            retitled.push_str(body);
            tab.set_auto_title(retitled);
        }
    }

    /// Insert `tab` at `index`, clamping to `[0, len]`. The newly-inserted
    /// tab becomes the active tab. Used by the cross-window drag-merge
    /// flow to drop a torn tab into the destination bar at the slot the
    /// user released over.
    pub fn insert(&mut self, index: usize, tab: Tab) -> TabId {
        let before = self.active_id();
        let idx = index.min(self.tabs.len());
        let id = tab.id;
        self.current_marks.take();
        self.tabs.insert(idx, tab);
        self.active = idx;
        self.note_activation(before);
        self.renumber_titles(Some((idx, id)));
        id
    }

    /// Insert `tab` at `index`, clamping to `[0, len]`, without activating it: the active tab, the
    /// activation history and attention marks are unchanged, and every `#N` prefix is renumbered.
    /// An agent opens helper tabs this way so the user's focus never moves.
    pub fn insert_inactive(&mut self, index: usize, tab: Tab) -> TabId {
        let had_tabs = !self.tabs.is_empty();
        let idx = index.min(self.tabs.len());
        let id = tab.id;
        self.current_marks.take();
        self.tabs.insert(idx, tab);
        // The active tab keeps its identity: an insert at or before its slot moves it right.
        self.active += usize::from(had_tabs && idx <= self.active);
        self.renumber_titles(Some((idx, id)));
        id
    }

    /// Remove the tab carrying `id`, keep the user on the nearest sensible
    /// neighbour, and renumber the remaining `#N` prefixes. No-op when no tab
    /// has that id.
    pub fn close(&mut self, id: TabId) {
        let before = self.active_id();
        if let Some(pos) = self.tabs.iter().position(|candidate| candidate.id == id) {
            self.current_marks.take();
            self.tabs.remove(pos);
            // Three cases for adjusting `active` after removing `pos`:
            //  - pos < active: every index above `pos` shifts down by 1,
            //    so the originally-active tab is now at `active - 1`.
            //  - pos == active: the active tab itself was just closed.
            //    Stay at the same numeric index (which now points at the
            //    next tab to the right). Clamp below if it was the last
            //    tab in the vec.
            //  - pos > active: the active tab kept its index — no change.
            //
            // Clamping alone is not enough: it only corrects an overflowing
            // index, so closing an inactive tab to the LEFT of the active one
            // would silently move focus (close tab #0 with tab #1 active → the
            // vec shrinks so old tab #2 becomes tab #1, but `active` stays at
            // 1 and the user loses their place). The `pos < active` decrement
            // is what keeps the same tab selected.
            if pos < self.active {
                self.active -= 1;
            }
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len().saturating_sub(1);
            }
            self.recompute_all_titles();
        }
        self.note_activation(before);
    }

    /// Make the tab at `index` the active one. No-op when `index` is out of
    /// range, so the current selection survives a stale request.
    pub fn activate(&mut self, index: usize) {
        let before = self.active_id();
        if index < self.tabs.len() {
            self.active = index;
        }
        self.note_activation(before);
    }

    /// Move the selection one tab to the right, wrapping from the last tab
    /// round to the first. No-op on an empty bar.
    pub fn next(&mut self) {
        let before = self.active_id();
        if !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
        self.note_activation(before);
    }

    /// Move the selection one tab to the left, wrapping from the first tab
    /// round to the last. No-op on an empty bar.
    pub fn prev(&mut self) {
        let before = self.active_id();
        if !self.tabs.is_empty() {
            self.active = if self.active == 0 {
                self.tabs.len() - 1
            } else {
                // When: active is non-zero, so stepping back stays inside the
                // bar and lands on the neighbour to its left.
                self.active - 1
            };
        }
        self.note_activation(before);
    }

    /// Reorder the tab at `from` to position `to` (used by drag-reorder).
    ///
    /// Re-anchors `self.active` so that the *same* `Tab` instance remains
    /// active after the move. Handling only the `from == active` case is not
    /// enough: dragging a *non-active* tab past the active slot shifts the
    /// active `Tab` to a new index, and leaving `self.active` pinned would
    /// make the tab bar highlight and the rendered pane disagree (user sees
    /// tab `#1` selected but the pane shows tab `#2`'s grid).
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            // When: from or to falls outside the bar, or both name one slot, so
            // there is no move to make and the drag is ignored.
            return;
        }
        self.current_marks.take();
        let moved = self.tabs.remove(from);
        self.tabs.insert(to, moved);
        self.active = if self.active == from {
            // The active tab itself was dragged → follow it.
            to
        } else if from < self.active && to >= self.active {
            // When: a tab left of active moved to its right or onto it, so the
            // active tab slides one slot left and keeps the same Tab selected.
            self.active - 1
        } else if from > self.active && to <= self.active {
            // When: a tab right of active moved to its left or onto it, so the
            // active tab slides one slot right and keeps the same Tab selected.
            self.active + 1
        } else {
            // When: from and to sit on one side of active, so the move leaves
            // the active tab's index unaffected.
            self.active
        };
        self.recompute_all_titles();
    }

    /// Pop a tab out of this bar — used to seed a new window when the user
    /// drags a tab off the bar.
    pub fn detach(&mut self, id: TabId) -> Option<Tab> {
        let before = self.active_id();
        let pos = self.tabs.iter().position(|candidate| candidate.id == id)?;
        self.current_marks.take();
        let tab = self.tabs.remove(pos);
        if pos < self.active {
            self.active -= 1;
        }
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        self.note_activation(before);
        self.recompute_all_titles();
        Some(tab)
    }
}

#[path = "tabs_marks.rs"]
mod tabs_marks;
pub use tabs_marks::{MarkKind, MarkStamps, TabMarks, BELL_GLYPH};

#[path = "tabs_title.rs"]
mod tabs_title;
pub use tabs_title::{
    fit_title_to_width, title_with_replaced_body, FittedTitle, TITLE_FIT_TOLERANCE_PX,
};
use tabs_title::{strip_index_prefix, title_body};

#[cfg(test)]
#[path = "tabs_tests.rs"]
mod tabs_tests;
