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
    /// Queue `text` as `id`'s latest transition, replacing one still waiting, unless `announce`
    /// does not list `id` or `text` is what `id` last said.
    pub(super) fn queue_transition(
        &mut self,
        settings: &ResolvedAccessibility,
        id: StatusSegmentId,
        text: String,
        assertive: bool,
        now: Instant,
    ) {
        if !settings.announce.contains(&id) {
            // When: `announce` does not list `id`, the segment never announces.
            return;
        }
        let replaced = self
            .queue
            .iter()
            .find(|pending| pending.id == id)
            .map(|pending| (pending.queued_at, pending.stamp));
        self.queue.retain(|pending| pending.id != id);
        // Health is measured against what the reader was told instead (A17), not its last words.
        if id != StatusSegmentId::Health
            && self.announced.get(&id).is_some_and(|(_, said)| *said == text)
        {
            // When: the latest transition says what `announced` last said, nothing new is queued.
            return;
        }
        // A replaced change keeps the waiting place of the one it replaces, its time and its
        // stamp (A17).
        let (queued_at, stamp) =
            replaced.unwrap_or_else(|| (now, sonicterm_ui::tabs::next_wait_stamp()));
        self.queue.push(Pending { id, text, assertive, queued_at, stamp });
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
}

impl App {
    /// Note what waits to be said at the dispatch that changed it, not at the next flush: health's
    /// severity and text, and the start of the alert slot's wait. Changes made before one flush
    /// are then said oldest first (rule 15); the flush samples health again and finds it the same.
    pub(in crate::app) fn note_waits_at_dispatch(&mut self) {
        let now = (self.dispatch_clock)();
        let settings = self.status_accessibility().clone();
        let watched: Vec<WindowId> = self
            .accessibility
            .iter()
            .filter(|(window_id, state)| {
                state.active
                    && !state.baseline_pending
                    && self.registry.windows.contains_key(window_id)
            })
            .map(|(window_id, _)| *window_id)
            .filter(|window_id| !self.is_about_window(*window_id))
            .collect();
        for window_id in watched {
            self.note_health(window_id, &settings, now);
            self.start_alert_wait(window_id, now);
        }
    }

    /// Queue `window_id`'s health change at `now`, as the flush does from the same sample, and
    /// record the state, so the flush finds nothing new. A return to what the reader was last told
    /// drops what waited (A17).
    fn note_health(&mut self, window_id: WindowId, settings: &ResolvedAccessibility, now: Instant) {
        let Some(inputs) = self.accessible_inputs(window_id) else {
            // When: `accessible_inputs` has nothing for `window_id`, there is no health to read.
            return;
        };
        let view = self.accessible_view(&[StatusSegmentId::Health], &inputs);
        let (severity, text) = health_state(&view, &self.i18n);
        let recovered = self.i18n.translate("status-accessible-recovered");
        let Some(state) = self.accessibility.get_mut(&window_id) else {
            // When: `accessibility` has no `window_id` entry, nothing is queued.
            return;
        };
        let back_to_told = state.told_health == (severity, text.clone());
        if back_to_told {
            // Health is back where the reader was told: nothing is news.
            state.queue.retain(|pending| pending.id != StatusSegmentId::Health);
        }
        if !back_to_told && (severity, &text) != (state.health, &state.health_text) {
            // Health changed since it was last sampled: the change waits from now.
            let words = text.clone().unwrap_or(recovered);
            let assertive = severity == Severity::Error;
            state.queue_transition(settings, StatusSegmentId::Health, words, assertive, now);
        }
        state.health = severity;
        state.health_text = text;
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
        let source = self.alert_kind_words(kind);
        let tab_text = tab.to_string();
        let phrase = i18n.t_args(
            "status-spoken-alert-tab",
            Some(&[("tab", tab_text.as_str()), ("sources", source.as_str())]),
        );
        format!("{} {phrase}", i18n.translate("status-spoken-alerts"))
    }

    /// The words for a mark of `kind`, as an alert names it.
    pub(super) fn alert_kind_words(&self, kind: MarkKind) -> String {
        let i18n = &self.i18n;
        match kind {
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
        }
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

#[cfg(test)]
#[path = "accessibility_tree_late_binding_tests.rs"]
mod accessibility_tree_late_binding_tests;

#[cfg(test)]
#[path = "accessibility_tree_review_tests.rs"]
mod accessibility_tree_review_tests;

#[cfg(test)]
#[path = "accessibility_tree_order_tests.rs"]
mod accessibility_tree_order_tests;
