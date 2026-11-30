//! Accessibility tree nodes, status health and announcement phrases.

use super::*;

/// The About window's row `index`, counted from the version row.
pub(crate) fn about_row_node(index: usize) -> NodeId {
    NodeId(TERMINAL_WINDOW | KIND_ABOUT_ROW | index as u64)
}

/// A fixed code per segment, written out rather than taken from the enum's order, so a node id
/// never changes when the catalog is reordered. Exhaustive: a new segment does not compile
/// without a code.
pub(super) fn segment_code(id: StatusSegmentId) -> u64 {
    match id {
        StatusSegmentId::Alerts => 1,
        StatusSegmentId::Health => 2,
        StatusSegmentId::Mem => 3,
        StatusSegmentId::Mode => 4,
        StatusSegmentId::Input => 5,
        StatusSegmentId::Clip => 6,
        StatusSegmentId::PathCheck => 7,
        StatusSegmentId::Link => 8,
        StatusSegmentId::Paste => 9,
        StatusSegmentId::Sel => 10,
        StatusSegmentId::Ime => 11,
        StatusSegmentId::Scroll => 12,
        StatusSegmentId::Cpu => 13,
        StatusSegmentId::Frame => 14,
        StatusSegmentId::Out => 15,
        StatusSegmentId::TabMem => 16,
        StatusSegmentId::Glyphs => 17,
        StatusSegmentId::History => 18,
        StatusSegmentId::Font => 19,
        StatusSegmentId::Zoom => 20,
        StatusSegmentId::Size => 21,
        StatusSegmentId::Window => 22,
    }
}

/// The node of segment `id`: the same in every tree, whatever the segment's position.
pub(crate) fn segment_node(id: StatusSegmentId) -> NodeId {
    NodeId(TERMINAL_WINDOW | KIND_SEGMENT | segment_code(id))
}

/// The segment a node id names, if it names one.
pub(super) fn segment_for_node(node: u64) -> Option<StatusSegmentId> {
    StatusSegmentId::ALL.into_iter().find(|id| segment_node(*id).0 == node)
}

/// The node of an integrated window's separate name band.
pub(crate) const NAME_BAND_NODE: NodeId = NodeId(TERMINAL_WINDOW | KIND_CAPTION | 16);

/// The node of caption `button`: the same in every tree.
pub(crate) fn caption_node(button: sonicterm_ui::window_band::CaptionButton) -> NodeId {
    use sonicterm_ui::window_band::CaptionButton;
    let code = match button {
        CaptionButton::Minimize => 1,
        CaptionButton::Maximize => 2,
        CaptionButton::Close => 3,
    };
    NodeId(TERMINAL_WINDOW | KIND_CAPTION | code)
}

/// The caption button a node id names, if it names one.
pub(super) fn caption_for_node(node: u64) -> Option<sonicterm_ui::window_band::CaptionButton> {
    sonicterm_ui::window_band::CaptionButton::ALL
        .into_iter()
        .find(|button| caption_node(*button).0 == node)
}

/// A rect in raster px.
pub(super) fn rect(left: f32, top: f32, width: f32, height: f32) -> Rect {
    Rect {
        x0: f64::from(left),
        y0: f64::from(top),
        x1: f64::from(left + width),
        y1: f64::from(top + height),
    }
}

/// Build a full tree: the window, the status line group with its segments (all live off), and
/// the announcement node, which is never hidden and never removed.
pub(crate) fn build_tree(inputs: &TreeInputs<'_>) -> TreeUpdate {
    let mut nodes = Vec::new();
    let mut children = Vec::new();
    if let Some((band, strip)) = inputs.strip {
        let mut group = Node::new(Role::Group);
        group.set_label(inputs.strip_label.clone());
        group.set_live(Live::Off);
        group.set_bounds(band);
        let mut segments = Vec::with_capacity(strip.segments.len());
        for segment in &strip.segments {
            let role =
                if segment.role == AccessibleRole::Button { Role::Button } else { Role::Label };
            let mut node = Node::new(role);
            node.set_label(segment.name.clone());
            node.set_live(Live::Off);
            node.set_bounds(rect(
                segment.left_px,
                band.y0 as f32,
                segment.width,
                (band.y1 - band.y0) as f32,
            ));
            node.add_action(AccessAction::Focus);
            if segment.role == AccessibleRole::Button {
                node.add_action(AccessAction::Click);
            }
            segments.push(segment_node(segment.id));
            nodes.push((segment_node(segment.id), node));
        }
        group.set_children(segments);
        nodes.push((STRIP_NODE, group));
        children.push(STRIP_NODE);
    }
    let mut announcement = Node::new(Role::Label);
    announcement.set_label(
        inputs.announcement.as_ref().map(|announced| announced.text.clone()).unwrap_or_default(),
    );
    announcement.set_description(inputs.announcements_label.clone());
    let assertive = inputs.announcement.as_ref().is_some_and(|announced| announced.assertive);
    announcement.set_live(if assertive { Live::Assertive } else { Live::Polite });
    announcement.set_bounds(inputs.announcement_bounds);
    nodes.push((ANNOUNCEMENT_NODE, announcement));
    children.push(ANNOUNCEMENT_NODE);
    if let Some((name, bounds, clickable)) = &inputs.name_band {
        // The name band is a button when its click does something, as a segment is; with
        // `click = "none"` it is a label.
        let mut node = Node::new(if *clickable { Role::Button } else { Role::Label });
        node.set_label(name.clone());
        node.set_bounds(*bounds);
        if *clickable {
            node.add_action(AccessAction::Click);
        }
        nodes.push((NAME_BAND_NODE, node));
        children.push(NAME_BAND_NODE);
    }
    for (button, name, bounds) in &inputs.caption {
        // Each self-drawn caption button is a pressable button, as the native one it replaces.
        let mut node = Node::new(Role::Button);
        node.set_label(name.clone());
        node.set_bounds(*bounds);
        node.add_action(AccessAction::Click);
        nodes.push((caption_node(*button), node));
        children.push(caption_node(*button));
    }
    let mut root = Node::new(Role::Window);
    root.set_label(inputs.title.clone());
    root.set_children(children);
    nodes.push((ROOT_NODE, root));
    let shown = |id: StatusSegmentId| {
        inputs.strip.is_some_and(|(_, strip)| strip.segments.iter().any(|segment| segment.id == id))
    };
    let focus = inputs.focus.filter(|id| shown(*id)).map_or(ROOT_NODE, segment_node);
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo {
            toolkit_name: Some("SonicTerm".to_owned()),
            ..TreeInfo::new(ROOT_NODE)
        }),
        tree_id: TreeId::ROOT,
        focus,
    }
}

/// Build the About window's tree: the window titled `title`, one label node per report row in
/// order, read as `label: value`, then the Copy button labelled from `copy`, which can be pressed.
pub(crate) fn build_about_tree(title: &str, rows: &[(String, String)], copy: &str) -> TreeUpdate {
    let mut nodes = Vec::with_capacity(rows.len() + 2);
    let mut children = Vec::with_capacity(rows.len() + 1);
    for (index, (label, value)) in rows.iter().enumerate() {
        let mut node = Node::new(Role::Label);
        node.set_label(format!("{label}: {value}"));
        node.set_value(value.clone());
        node.add_action(AccessAction::Focus);
        children.push(about_row_node(index));
        nodes.push((about_row_node(index), node));
    }
    let mut button = Node::new(Role::Button);
    // The drawn label is bracketed, `[ Copy ]`; a screen reader says only the word.
    button.set_label(copy.trim().trim_start_matches('[').trim_end_matches(']').trim().to_owned());
    button.add_action(AccessAction::Focus);
    button.add_action(AccessAction::Click);
    children.push(ABOUT_COPY_NODE);
    nodes.push((ABOUT_COPY_NODE, button));
    let mut root = Node::new(Role::Window);
    root.set_label(title.to_owned());
    root.set_children(children);
    nodes.push((ROOT_NODE, root));
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo {
            toolkit_name: Some("SonicTerm".to_owned()),
            ..TreeInfo::new(ROOT_NODE)
        }),
        tree_id: TreeId::ROOT,
        focus: ROOT_NODE,
    }
}

/// The health segment's severity in `view`, from its tones.
pub(crate) fn health_severity(view: &StatusLineView) -> Severity {
    let Some(health) = view.segments.iter().find(|segment| segment.id == StatusSegmentId::Health)
    else {
        // When: the view has no `Health` segment, nothing is wrong that it shows.
        return Severity::None;
    };
    let tones = || health.parts.iter().map(|part| part.tone);
    if tones().any(|tone| tone == StatusTone::Error) {
        Severity::Error
    } else if tones().any(|tone| matches!(tone, StatusTone::Warn | StatusTone::ChipWarn)) {
        // When: `tones` has a warning part but no error part, the segment warns.
        Severity::Warn
    } else {
        // When: `tones` has no warning or error part, the segment reports nothing wrong.
        Severity::None
    }
}

/// Health's severity in `view` and its spoken name with any warning cue; `None` while nothing is
/// wrong.
pub(super) fn health_state(
    view: &StatusLineView,
    i18n: &sonicterm_ui::i18n::I18n,
) -> (Severity, Option<String>) {
    let severity = health_severity(view);
    if severity == Severity::None {
        // When: `severity` is None, nothing is wrong and there is nothing to say.
        return (Severity::None, None);
    }
    let health = [CommittedSegment {
        id: StatusSegmentId::Health,
        left_px: 0.0,
        width: 1.0,
        clickable: false,
    }];
    let text = accessible_strip(&health, view, false, i18n)
        .segments
        .into_iter()
        .next()
        .map(|segment| segment.name);
    (severity, text)
}

impl WindowAccessibility {
    /// Queue `text` as `id`'s latest transition, carrying `mark`, replacing one still waiting,
    /// unless `announce` does not list `id` or `text` is what `id` last said. Returns whether it
    /// was queued.
    pub(super) fn queue_transition(
        &mut self,
        settings: &ResolvedAccessibility,
        id: StatusSegmentId,
        text: String,
        (assertive, needs_you, repeat, jump): (bool, bool, bool, bool),
        mark: Option<QueuedMark>,
        now: Instant,
    ) -> bool {
        if !settings.announce.contains(&id) {
            // When: `announce` does not list `id`, the segment never announces.
            return false;
        }
        // A jump and a passive transition wait in separate slots: neither replaces the other, so
        // where focus went and the latest alert are both said, the jump (queued first) first.
        self.queue.retain(|pending| pending.id != id || pending.jump != jump);
        if !repeat && self.announced.get(&id).is_some_and(|(_, said)| *said == text) {
            // When: not `repeat` and the latest transition says what `announced` last said,
            // nothing new is queued; an agent needing the user again, or a jump, is always news.
            return false;
        }
        self.queue.push(Pending { id, text, assertive, queued_at: now, needs_you, jump, mark });
        true
    }

    /// Tests: how many announcements this window delivered.
    #[cfg(test)]
    pub(in crate::app) fn delivered_count(&self) -> u64 {
        self.delivered
    }

    /// Before a tree that says the same words as the last one in a new delivery, send one with the
    /// announcement cleared: a platform reader announces only a changed live label.
    pub(super) fn clear_a_repeat(&mut self, inputs: &TreeInputs) {
        let repeat = self.spoken.as_ref().zip(inputs.announcement.as_ref());
        if repeat.is_some_and(|(said, now)| said.text == now.text && said.serial != now.serial) {
            // The same words in a new delivery: cleared first, set by the caller's update.
            self.send(build_tree(&TreeInputs { announcement: None, ..inputs.clone() }));
        }
        self.spoken.clone_from(&inputs.announcement);
    }

    /// When `pending` may be delivered: after its segment's interval and the announcement spacing.
    pub(super) fn ready_at(&self, pending: &Pending, interval: Duration) -> Instant {
        let segment = self
            .announced
            .get(&pending.id)
            .map_or(pending.queued_at, |(at, _)| (*at + interval).max(pending.queued_at));
        self.last_delivery.map_or(segment, |last| segment.max(last + ANNOUNCE_SPACING))
    }

    /// When the next queued transition becomes ready.
    pub(super) fn next_wake(&self, settings: &ResolvedAccessibility) -> Option<Instant> {
        let interval = Duration::from_millis(settings.announce_min_interval_ms);
        self.queue
            .iter()
            .filter(|pending| settings.announce.contains(&pending.id))
            .map(|pending| self.ready_at(pending, interval))
            .min()
    }
}

impl App {
    /// Whether the applied alerts sources list `needs_you`, read from the configuration rather
    /// than a window's last sync, so a reader that connected before that sync still hears it.
    pub(super) fn lists_needs_you(&self, _window_id: WindowId) -> bool {
        self.needs_you_listed()
    }

    /// The words for `kind` newly marked on tab `tab` of `window_id`; `None` once the tab closed,
    /// or for an agent needing the user while the window's sources leave `needs_you` out.
    pub(super) fn mark_phrase(
        &self,
        window_id: WindowId,
        tab: TabId,
        kind: MarkKind,
    ) -> Option<String> {
        if kind == MarkKind::NeedsYou && !self.lists_needs_you(window_id) {
            // When: kind is NeedsYou and the window's sources leave it out, it is not announced.
            return None;
        }
        let index = self.registry.windows.get(&window_id)?.tabs.index_of(tab)?;
        Some(self.alert_phrase(index + 1, kind))
    }

    /// The newest mark in `window_id` no reader has heard. On a `baseline` flush, what was there
    /// when the reader connected is heard first: marks made up to then are not news, and one made
    /// after, which a tab brought here since, still is.
    pub(super) fn unheard_mark(
        &mut self,
        window_id: WindowId,
        baseline: bool,
    ) -> Option<(u64, TabId, MarkKind)> {
        // On a baseline flush, the marks made before the reader connected are heard first.
        if baseline {
            let connected =
                self.accessibility.get(&window_id).map_or(0, |state| state.baseline_serial);
            if let Some(window) = self.registry.windows.get_mut(&window_id) {
                window.tabs.hear_marks_through(connected);
            }
        }
        self.registry.windows.get(&window_id)?.tabs.newest_unheard_mark()
    }

    /// Keep `window_id`'s alert slot on `unheard`, its newest unheard mark, or empty. An alert
    /// for any other mark is dropped, as is a jump whose tab left the window it named. A waiting
    /// alert for the same mark keeps its place, worded for the tab's number now. A mark a queued
    /// jump names is heard when the jump is said; one not said at all (its source or segment
    /// left out, or the words said last) is heard now, so it is never replayed later.
    pub(super) fn queue_alert(
        &mut self,
        window_id: WindowId,
        settings: &ResolvedAccessibility,
        unheard: Option<(u64, TabId, MarkKind)>,
        now: Instant,
    ) {
        let newest = unheard.map(|(serial, tab, _)| (window_id, tab, serial));
        let alert = self.unheard_alert(window_id, unheard);
        let registry = &self.registry;
        let Some(state) = self.accessibility.get_mut(&window_id) else {
            // When: `accessibility` has no `window_id` entry, there is no slot to keep.
            return;
        };
        let jumps: Vec<QueuedMark> = state
            .queue
            .iter()
            .filter(|pending| pending.jump)
            .filter_map(|pending| pending.mark)
            .filter(|(holder, tab, _)| {
                registry
                    .windows
                    .get(holder)
                    .is_some_and(|window| window.tabs.index_of(*tab).is_some())
            })
            .collect();
        state.queue.retain(|pending| {
            let Some(mark) = pending.mark else {
                // When: `pending.mark` is None, the entry names no mark and stays.
                return true;
            };
            if pending.jump {
                // When: `pending.jump` holds, it stays while its tab is where it named it.
                return jumps.contains(&mark);
            }
            Some(mark) == newest && !jumps.contains(&mark)
        });
        let Some(mark @ (_, _, serial)) = newest else {
            // When: `newest` is None, every mark here was heard and the slot stays empty.
            return;
        };
        if jumps.contains(&mark) {
            // When: a queued jump names `mark`, saying the jump hears it.
            return;
        }
        let needs_you = unheard.is_some_and(|(_, _, kind)| kind == MarkKind::NeedsYou);
        let waiting =
            state.queue.iter_mut().find(|pending| !pending.jump && pending.mark == newest);
        let queued = match (alert, waiting) {
            (Some((phrase, _)), Some(waiting)) => {
                // The same mark still waits: it keeps its place, worded for its tab's number now.
                waiting.text = phrase;
                true
            }
            (Some((phrase, _)), None) => {
                let flags = (false, needs_you, needs_you, false);
                state.queue_transition(
                    settings,
                    StatusSegmentId::Alerts,
                    phrase,
                    flags,
                    newest,
                    now,
                )
            }
            (None, _) => false,
        };
        if !queued {
            // A mark that is not said is heard now, so listing its source again never replays it.
            if let Some(window) = self.registry.windows.get_mut(&window_id) {
                window.tabs.hear_marks_through(serial);
            }
        }
    }

    /// The reader heard `delivered`'s mark: an alert hears it and every older mark of its window,
    /// a jump only the tab it named. They stay heard wherever their tabs move.
    pub(super) fn hear_delivered(&mut self, delivered: Option<(QueuedMark, bool)>) {
        let Some(((holder, tab, serial), jump)) = delivered else {
            // When: `delivered` is None, the announcement said no mark.
            return;
        };
        let Some(window) = self.registry.windows.get_mut(&holder) else {
            // When: `windows` has no `holder`, its tabs closed with it.
            return;
        };
        if jump {
            // A jump hears only the tab it named.
            window.tabs.hear_tab_through(tab, serial);
        } else {
            // When: `jump` is false, the alert was the window's newest unheard mark.
            window.tabs.hear_marks_through(serial);
        }
    }

    /// The words for `unheard`, the newest unheard mark of `window_id`, and the tab and serial
    /// its queued alert carries; `None` when it is left out or its tab is gone.
    pub(super) fn unheard_alert(
        &self,
        window_id: WindowId,
        unheard: Option<(u64, TabId, MarkKind)>,
    ) -> Option<(String, (TabId, u64))> {
        let (serial, tab, kind) = unheard?;
        Some((self.mark_phrase(window_id, tab, kind)?, (tab, serial)))
    }

    /// Tell a connected reader that focus went to tab number `tab` of `target` for `kind`: the
    /// reader of `target`, else that of `source`, where the key was pressed. It is an `alerts`
    /// announcement said even if repeated and kept whatever the passive sources list. Once said,
    /// it hears the named tab's mark, and only that one; it is dropped if the tab leaves first.
    pub(in crate::app) fn announce_jump(
        &mut self,
        (source, target): (WindowId, WindowId),
        tab: usize,
        kind: MarkKind,
    ) {
        let text = self.alert_phrase(tab, kind);
        let settings = self.status_accessibility().clone();
        let listening =
            |id: &WindowId| self.accessibility.get(id).is_some_and(|state| state.active);
        let Some(window_id) = [target, source].into_iter().find(listening) else {
            // When: `find(listening)` finds no window, neither `target` nor `source` has a reader.
            return;
        };
        let named = self.registry.windows.get(&target).and_then(|window| {
            window.tabs.mark_of(tab.wrapping_sub(1)).map(|(id, serial)| (target, id, serial))
        });
        let Some(state) = self.accessibility.get_mut(&window_id) else {
            // When: the listening window has no state, nothing is told.
            return;
        };
        let alerts = StatusSegmentId::Alerts;
        let flags = (false, false, true, true);
        state.queue_transition(&settings, alerts, text, flags, named, Instant::now());
    }

    /// Tests: what `window_id`'s announcement node says now.
    #[cfg(test)]
    pub(in crate::app) fn __test_announcement(&self, window_id: WindowId) -> Option<String> {
        self.accessibility.get(&window_id)?.announcement.as_ref().map(|said| said.text.clone())
    }

    /// The words for a new `kind` mark on tab number `tab`; a finish says the duration its mark
    /// recorded, which a visit to the tab since does not clear.
    pub(super) fn alert_phrase(&self, tab: usize, kind: MarkKind) -> String {
        let i18n = &self.i18n;
        let source = match kind {
            MarkKind::Bell => i18n.translate("status-spoken-alert-bell"),
            MarkKind::Notify => i18n.translate("status-spoken-alert-notify"),
            MarkKind::NeedsYou => i18n.translate("status-spoken-alert-needs-you"),
            MarkKind::Finished(secs) => {
                // Say how long the command ran.
                let duration = format_duration(secs);
                i18n.t_args(
                    "status-spoken-alert-finished",
                    Some(&[("duration", duration.as_str())]),
                )
            }
        };
        let tab_text = tab.to_string();
        let phrase = i18n.t_args(
            "status-spoken-alert-tab",
            Some(&[("tab", tab_text.as_str()), ("sources", source.as_str())]),
        );
        format!("{} {phrase}", i18n.translate("status-spoken-alerts"))
    }
}

#[cfg(test)]
#[path = "accessibility_tree_tests.rs"]
mod accessibility_tree_tests;

#[cfg(test)]
#[path = "accessibility_tree_caption_tests.rs"]
mod accessibility_tree_caption_tests;

#[cfg(test)]
#[path = "accessibility_tree_needs_you_tests.rs"]
mod accessibility_tree_needs_you_tests;
