//! A reference model of what a connected reader hears about tab marks and jumps, run against the
//! real App over seeded random sequences: after every step both must have said the same words,
//! in the same order, and agree on whether anything still waits. A failing sequence prints its
//! seed and steps, so a new repro becomes one more seed, not one more patch.
//!
//! The model is a few plain rules over plain data, independent of the App's code:
//! - a tab holds its newest mark of each kind, each heard or not, and takes them when it moves;
//! - a window says its newest unheard mark (newer than any mark a closed tab took with it) under
//!   the tab's number when it is said, and that hears it and every older mark of the window;
//! - a jump says a tab and kind it named, if that tab is still where it was and never left, and
//!   hears only that mark;
//! - a jump answers a key press: it is said before a waiting alert, as soon as the interval
//!   allows; a newer jump replaces a waiting one;
//! - a mark whose source is left out is let go unsaid, a waiting alert keeps its place, one
//!   segment speaks at most once per interval, and words that echo the last alert are not said
//!   again unless an agent needs the user.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use sonicterm_cfg::keymap::Action;
use sonicterm_cfg::status_line::AlertsSettings;
use winit::window::WindowId;

use super::super::accessibility_tests::*;
use super::*;

/// How many sequences run, and how many steps each takes.
const SEQUENCES: u64 = 1200;
const STEPS: usize = 40;
/// The seed CI runs from; set `SONICTERM_MODEL_SEED` to try another.
const SEED: u64 = 0x5EED_1974;
/// The alerts interval the App applies by default.
const INTERVAL: Duration = Duration::from_millis(5000);
/// The spacing between any two deliveries.
const SPACING: Duration = Duration::from_millis(500);

/// A small deterministic generator (SplitMix64), so a seed always gives the same sequence.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap_or(1)).unwrap_or(0)
    }
}

/// Which mark a step makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bell,
    Notify,
    NeedsYou,
}

/// One step of a sequence. Windows and tabs are named by their position at the time of the step.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Mark tab `tab` of window `window`.
    Mark { window: usize, tab: usize, kind: Kind },
    /// Visit tab `tab` of window `window`, then return to its first tab.
    Visit { window: usize, tab: usize },
    /// Move tab `tab` of window `from` to the end of window `to`.
    Move { from: usize, tab: usize, to: usize },
    /// Move tab `from` of window `window` to position `to`.
    Reorder { window: usize, from: usize, to: usize },
    /// Close tab `tab` of window `window`.
    Close { window: usize, tab: usize },
    /// Jump from window `window` to the next tab needing the user.
    Jump { window: usize },
    /// Leave out, or list again, `needs_you` or `bell`.
    Sources { needs_you: bool, bell: bool },
    /// Move tab `tab` of window `from` to window `to` and straight back to where it was, with
    /// no flush between, as two quick drags would.
    RoundTrip { from: usize, tab: usize, to: usize },
    /// Let `secs` seconds pass, flushing every half second.
    Wait { secs: u64 },
    /// Run the next step with no flush before it.
    Hold,
}

/// A tab in the model: who it is, whether it is blocked, and its newest mark of each kind.
#[derive(Debug, Clone)]
struct ModelTab {
    id: u64,
    arrival: u64,
    blocked: bool,
    /// Kind → (serial, heard).
    marks: BTreeMap<u8, (u64, bool)>,
    /// The drawn bell and notify marks, cleared by a visit.
    drawn_bell: bool,
    drawn_notify: bool,
}

/// A window in the model.
#[derive(Debug, Clone, Default)]
struct ModelWindow {
    tabs: Vec<ModelTab>,
    closed_mark: u64,
    /// When the alert slot began to wait.
    waiting_since: Option<u64>,
    /// (tab id, arrival, kind) of a waiting jump.
    jump: Option<(u64, u64, u8)>,
    /// When the alerts segment last spoke, and what it said.
    last_alert: Option<(u64, String)>,
    /// When anything was last said.
    last_delivery: Option<u64>,
    /// Everything said so far.
    said: Vec<String>,
}

/// The whole model: windows in order, the clock in milliseconds, and the applied sources.
#[derive(Debug, Clone)]
struct Model {
    windows: Vec<ModelWindow>,
    now: u64,
    serial: u64,
    arrival: u64,
    needs_you: bool,
    bell: bool,
    /// The tabs that needed the user after the last step, by id.
    needing: Vec<u64>,
}

fn word(kind: u8) -> &'static str {
    match kind {
        0 => "bell",
        1 => "notification",
        _ => "needs you",
    }
}

impl Model {
    fn new(shape: &[usize]) -> Self {
        let mut model = Self {
            windows: Vec::new(),
            now: 0,
            serial: 0,
            arrival: 0,
            needs_you: true,
            bell: true,
            needing: Vec::new(),
        };
        let mut next_id = 0;
        for count in shape {
            let mut window = ModelWindow::default();
            for _ in 0..*count {
                next_id += 1;
                model.arrival += 1;
                window.tabs.push(ModelTab {
                    id: next_id,
                    arrival: model.arrival,
                    blocked: false,
                    marks: BTreeMap::new(),
                    drawn_bell: false,
                    drawn_notify: false,
                });
            }
            model.windows.push(window);
        }
        model
    }

    fn note(&mut self, window: usize, tab: usize, kind: u8) {
        self.serial += 1;
        let serial = self.serial;
        self.windows[window].tabs[tab].marks.insert(kind, (serial, false));
    }

    /// After every step: a tab that newly needs the user gets a needs-you mark.
    fn record_needs_you(&mut self) {
        let mut now = Vec::new();
        for window in 0..self.windows.len() {
            for tab in 0..self.windows[window].tabs.len() {
                let current = &self.windows[window].tabs[tab];
                if current.blocked {
                    if self.needs_you && !self.needing.contains(&current.id) {
                        self.note(window, tab, 2);
                    }
                    now.push(self.windows[window].tabs[tab].id);
                }
            }
        }
        self.needing = now;
    }

    fn listed(&self, kind: u8) -> bool {
        match kind {
            0 => self.bell,
            1 => true,
            _ => self.needs_you,
        }
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::Mark { window, tab, kind } => {
                if tab == 0 {
                    // The active tab is never marked; an agent there is seen.
                    return;
                }
                match kind {
                    Kind::Bell if self.bell => {
                        let fresh = !self.windows[window].tabs[tab].drawn_bell;
                        self.windows[window].tabs[tab].drawn_bell = true;
                        if fresh {
                            self.note(window, tab, 0);
                        }
                    }
                    Kind::Notify => {
                        let fresh = !self.windows[window].tabs[tab].drawn_notify;
                        self.windows[window].tabs[tab].drawn_notify = true;
                        if fresh {
                            self.note(window, tab, 1);
                        }
                    }
                    Kind::NeedsYou => self.windows[window].tabs[tab].blocked = true,
                    Kind::Bell => {}
                }
            }
            Step::Visit { window, tab } => {
                let visited = &mut self.windows[window].tabs[tab];
                visited.drawn_bell = false;
                visited.drawn_notify = false;
                visited.blocked = false;
                let first = &mut self.windows[window].tabs[0];
                first.drawn_bell = false;
                first.drawn_notify = false;
            }
            Step::Move { from, tab, to } => {
                let mut moved = self.windows[from].tabs.remove(tab);
                self.arrival += 1;
                moved.arrival = self.arrival;
                self.windows[to].tabs.push(moved);
                // The destination activates the moved tab, then the user returns to tab 1.
                let last = self.windows[to].tabs.len() - 1;
                for index in [last, 0] {
                    let seen = &mut self.windows[to].tabs[index];
                    seen.drawn_bell = false;
                    seen.drawn_notify = false;
                }
                let first = &mut self.windows[from].tabs[0];
                first.drawn_bell = false;
                first.drawn_notify = false;
            }
            Step::Reorder { window, from, to } => {
                let moved = self.windows[window].tabs.remove(from);
                self.windows[window].tabs.insert(to, moved);
            }
            Step::RoundTrip { from, tab, to } => {
                let mut moved = self.windows[from].tabs.remove(tab);
                self.arrival += 2;
                moved.arrival = self.arrival;
                // Activated in `to`, then in `from` again; the user returns to tab 1 there. When it
                // leaves `to`, `to` falls back to its last tab, which is visited.
                moved.drawn_bell = false;
                moved.drawn_notify = false;
                if let Some(last) = self.windows[to].tabs.last_mut() {
                    last.drawn_bell = false;
                    last.drawn_notify = false;
                }
                self.windows[from].tabs.insert(tab, moved);
                for window in [from, to] {
                    let first = &mut self.windows[window].tabs[0];
                    first.drawn_bell = false;
                    first.drawn_notify = false;
                }
            }
            Step::Close { window, tab } => {
                let closed = self.windows[window].tabs.remove(tab);
                let newest = closed.marks.values().map(|(serial, _)| *serial).max().unwrap_or(0);
                let target = &mut self.windows[window];
                target.closed_mark = target.closed_mark.max(newest);
                let first = &mut target.tabs[0];
                first.drawn_bell = false;
                first.drawn_notify = false;
            }
            Step::Jump { window } => self.jump(window),
            Step::Sources { needs_you, bell } => {
                self.needs_you = needs_you;
                self.bell = bell;
            }
            Step::Wait { .. } | Step::Hold => {}
        }
        if !matches!(step, Step::Wait { .. } | Step::Hold) {
            self.record_needs_you();
        }
    }

    /// The App's jump: the next blocked tab after the active one here, else in a later window.
    fn jump(&mut self, from: usize) {
        let agents = self.windows.iter().any(|window| window.tabs.iter().any(|tab| tab.blocked));
        let qualifies = |tab: &ModelTab| {
            if agents {
                tab.blocked.then_some(2)
            } else if tab.drawn_notify {
                Some(1)
            } else {
                tab.drawn_bell.then_some(0)
            }
        };
        let here = (1..self.windows[from].tabs.len()).find_map(|index| {
            qualifies(&self.windows[from].tabs[index]).map(|kind| (from, index, kind))
        });
        let target = here.or_else(|| {
            (0..self.windows.len()).filter(|window| *window != from).find_map(|window| {
                (0..self.windows[window].tabs.len()).find_map(|index| {
                    qualifies(&self.windows[window].tabs[index]).map(|kind| (window, index, kind))
                })
            })
        });
        let Some((window, index, kind)) = target else {
            return;
        };
        let moved = index != 0;
        if !moved && window == from {
            return;
        }
        if !moved {
            // Only a focus request: never said in this model (no window takes focus here).
            return;
        }
        // The jump activates the tab: its drawn marks go, and an agent there is seen.
        let tab = &mut self.windows[window].tabs[index];
        tab.drawn_bell = false;
        tab.drawn_notify = false;
        let (id, arrival) = (tab.id, tab.arrival);
        // The reader of the target window hears it; every window has a reader here.
        self.windows[window].jump = Some((id, arrival, kind));
        // The step's caller returns the user to tab 1 afterwards, as a key elsewhere would.
        let first = &mut self.windows[window].tabs[0];
        first.drawn_bell = false;
        first.drawn_notify = false;
        let tab = &mut self.windows[window].tabs[index];
        if kind == 2 {
            tab.blocked = false;
        }
    }

    fn newest_unheard(&self, window: usize) -> Option<(usize, u8, u64)> {
        let target = &self.windows[window];
        let jump = target.jump;
        target
            .tabs
            .iter()
            .enumerate()
            .flat_map(|(index, tab)| {
                tab.marks.iter().map(move |(kind, mark)| (index, *kind, *mark, tab.id))
            })
            .filter(|(_, _, (serial, heard), _)| !heard && *serial > target.closed_mark)
            .max_by_key(|(_, _, (serial, _), _)| *serial)
            .filter(|(_, kind, _, id)| {
                jump.is_none_or(|(tab, _, jumped)| !(tab == *id && jumped == *kind))
            })
            .map(|(index, kind, (serial, _), _)| (index, kind, serial))
    }

    fn ready(&self, window: usize, since: u64) -> u64 {
        let target = &self.windows[window];
        let interval = u64::try_from(INTERVAL.as_millis()).unwrap_or(0);
        let spacing = u64::try_from(SPACING.as_millis()).unwrap_or(0);
        let segment =
            target.last_alert.as_ref().map_or(since, |(at, _)| (at + interval).max(since));
        target.last_delivery.map_or(segment, |last| segment.max(last + spacing))
    }

    /// One flush of window `window` at the current time: let go, settle, deliver at most one.
    fn flush(&mut self, window: usize) {
        for tab in &mut self.windows[window].tabs {
            for (kind, mark) in &mut tab.marks {
                let listed = match kind {
                    0 => self.bell,
                    1 => true,
                    _ => self.needs_you,
                };
                if !listed {
                    mark.1 = true;
                }
            }
        }
        if let Some((tab, arrival, _)) = self.windows[window].jump {
            let current = self.windows[window]
                .tabs
                .iter()
                .any(|held| held.id == tab && held.arrival == arrival);
            if !current {
                self.windows[window].jump = None;
            }
        }
        let waiting = self.newest_unheard(window).is_some();
        let now = self.now;
        let target = &mut self.windows[window];
        target.waiting_since = waiting.then(|| target.waiting_since.unwrap_or(now));
        // A jump answers a key press: it goes before a waiting alert, once the interval allows.
        let pick = match (target.jump, target.waiting_since) {
            (Some(_), _) => Some((true, now)),
            (None, Some(alert)) => Some((false, alert)),
            (None, None) => None,
        };
        let Some((is_jump, since)) = pick else {
            return;
        };
        if self.ready(window, since) > now {
            return;
        }
        if is_jump {
            let (tab, _, kind) = self.windows[window].jump.take().unwrap_or_default();
            let index = self.windows[window].tabs.iter().position(|held| held.id == tab);
            if let Some(index) = index {
                let text = format!("Alerts tab {}: {}", index + 1, word(kind));
                self.say(window, text);
                if let Some(mark) = self.windows[window].tabs[index].marks.get_mut(&kind) {
                    mark.1 = true;
                }
            }
        } else {
            let mark = self.newest_unheard(window);
            self.windows[window].waiting_since = None;
            if let Some((index, kind, serial)) = mark {
                let text = format!("Alerts tab {}: {}", index + 1, word(kind));
                let echo =
                    self.windows[window].last_alert.as_ref().is_some_and(|(_, said)| *said == text);
                if kind == 2 || !echo {
                    self.say(window, text);
                }
                for tab in &mut self.windows[window].tabs {
                    for mark in tab.marks.values_mut() {
                        if mark.0 <= serial {
                            mark.1 = true;
                        }
                    }
                }
            }
        }
        let _ = self.listed(0);
        // A delivery may leave the next one ready only after the spacing; the next flush finds it.
        let waiting = self.newest_unheard(window).is_some();
        let target = &mut self.windows[window];
        target.waiting_since = waiting.then(|| target.waiting_since.unwrap_or(now));
    }

    fn say(&mut self, window: usize, text: String) {
        let now = self.now;
        let target = &mut self.windows[window];
        target.last_alert = Some((now, text.clone()));
        target.last_delivery = Some(now);
        target.said.push(text);
    }

    /// Whether window `window` still has something to say.
    fn pending(&self, window: usize) -> bool {
        self.windows[window].jump.is_some() || self.newest_unheard(window).is_some()
    }
}

/// A random step valid for `model`'s current shape.
fn step(rng: &mut Rng, model: &Model) -> Step {
    let windows = model.windows.len();
    let window = rng.below(windows);
    let tabs = model.windows[window].tabs.len();
    match rng.below(10) {
        0..=2 => Step::Mark {
            window,
            tab: rng.below(tabs),
            kind: [Kind::Bell, Kind::Notify, Kind::NeedsYou][rng.below(3)],
        },
        3 => Step::Visit { window, tab: rng.below(tabs) },
        4 if tabs > 1 => {
            let to = (window + 1 + rng.below(windows - 1)) % windows;
            Step::Move { from: window, tab: 1 + rng.below(tabs - 1), to }
        }
        5 if tabs > 2 => {
            Step::Reorder { window, from: 1 + rng.below(tabs - 1), to: 1 + rng.below(tabs - 1) }
        }
        6 if tabs > 2 => Step::Close { window, tab: 1 + rng.below(tabs - 1) },
        7 => Step::Jump { window },
        9 if tabs > 1 && rng.below(3) == 0 => {
            let to = (window + 1 + rng.below(windows - 1)) % windows;
            Step::RoundTrip { from: window, tab: 1 + rng.below(tabs - 1), to }
        }
        9 if rng.below(2) == 0 => Step::Hold,
        8 if rng.below(4) == 0 => {
            Step::Sources { needs_you: rng.below(3) != 0, bell: rng.below(3) != 0 }
        }
        _ => Step::Wait { secs: 1 + u64::try_from(rng.below(7)).unwrap_or(0) },
    }
}

/// The App side: windows of `shape` tabs, each with a reader, tab 1 of each active.
struct Real {
    app: App,
    windows: Vec<WindowId>,
    start: Instant,
    now: Duration,
    heard: Vec<Vec<String>>,
    counts: Vec<u64>,
}

impl Real {
    fn new(shape: &[usize]) -> Self {
        let mut app = App::new(
            sonicterm_cfg::theme::Theme::default(),
            sonicterm_cfg::config::Config::default(),
            sonicterm_cfg::keymap::Keymap::default(),
        );
        app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
        let mut windows = Vec::new();
        for count in shape {
            let titles: Vec<String> = (0..*count).map(|index| format!("t{index}")).collect();
            let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
            let id = app.__test_seed_child_window(&titles);
            app.registry.window_keys.intern(id);
            let window = app.registry.windows.get_mut(&id).unwrap();
            window.test_pane_viewport =
                Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
            window.tabs.activate(0);
            windows.push(id);
        }
        // No window takes keyboard focus, so a jump that only raises a window is never said.
        let _ = app.sync_status_line(Instant::now());
        let start = Instant::now();
        for id in &windows {
            activate(&mut app, *id, start);
        }
        let counts = windows.iter().map(|id| access(&app, *id).delivered_count()).collect();
        let heard = vec![Vec::new(); windows.len()];
        Self { app, windows, start, now: Duration::ZERO, heard, counts }
    }

    /// Report `blocked` or `working` from `pane`, as its agent would; a report that repeats the
    /// stored state carries no new summary and is skipped.
    fn report(&mut self, pane: u64, blocked: bool) {
        let bytes: &[u8] = if blocked {
            b"\x1b]7501;state=blocked:kind=permission\x07"
        } else {
            b"\x1b]7501;state=working\x07"
        };
        let summary = {
            let pane = self.app.registry.pane_mut(pane).unwrap();
            let events = pane.parser.lock().advance(bytes);
            events.into_iter().rev().find_map(|event| match event {
                sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
                _ => None,
            })
        };
        if let Some(summary) = summary {
            self.app.note_program_status(pane, summary);
        }
    }

    /// Make every pane report what the model says its tab's agent is: blocked or working.
    fn sync_agents(&mut self, model: &Model) {
        for (slot, id) in self.windows.clone().iter().enumerate() {
            for (index, tab) in model.windows[slot].tabs.iter().enumerate() {
                let pane = self.app.registry.windows[id].tab_states[index].active_pane;
                let blocked = self.app.registry.windows[id].panes[&pane]
                    .program_status
                    .top
                    .is_some_and(|top| top.state == sonicterm_vt::vt::StatusState::Blocked);
                if blocked != tab.blocked {
                    self.report(pane, tab.blocked);
                }
            }
        }
    }

    fn apply(&mut self, step: Step) {
        let window_of = |index: usize| self.windows[index];
        match step {
            Step::Mark { window, tab, kind } => {
                let id = window_of(window);
                match kind {
                    Kind::Bell => {
                        if self.app.registry.windows[&id]
                            .alert_settings
                            .is_some_and(|alerts| alerts.bell)
                        {
                            self.app
                                .registry
                                .windows
                                .get_mut(&id)
                                .unwrap()
                                .tabs
                                .mark(tab, |marks| marks.bell = true);
                        }
                    }
                    Kind::Notify => {
                        self.app
                            .registry
                            .windows
                            .get_mut(&id)
                            .unwrap()
                            .tabs
                            .mark(tab, |marks| marks.notify = true);
                    }
                    Kind::NeedsYou => {}
                }
            }
            Step::Visit { window, tab } => {
                let id = window_of(window);
                let tabs = &mut self.app.registry.windows.get_mut(&id).unwrap().tabs;
                tabs.activate(tab);
                tabs.activate(0);
            }
            Step::Move { from, tab, to } => {
                let (source, target) = (window_of(from), window_of(to));
                let end = self.app.registry.windows[&target].tabs.len();
                self.app.transfer_tab(Some(source), tab, Some(target), end).expect("the tab moves");
                for id in [source, target] {
                    self.app.registry.windows.get_mut(&id).unwrap().tabs.activate(0);
                }
            }
            Step::Reorder { window, from, to } => {
                let id = window_of(window);
                self.app.registry.windows.get_mut(&id).unwrap().reorder_tab(from, to);
                self.app.registry.windows.get_mut(&id).unwrap().tabs.activate(0);
            }
            Step::Close { window, tab } => {
                let id = window_of(window);
                assert!(self.app.close_tab_at_in_child(id, tab));
                self.app.registry.windows.get_mut(&id).unwrap().tabs.activate(0);
            }
            Step::Jump { window } => {
                let id = window_of(window);
                let _ = self.app.run_action_for_window(&Action::FocusNextNeedsYou, id);
                for id in self.windows.clone() {
                    self.app.registry.windows.get_mut(&id).unwrap().tabs.activate(0);
                }
            }
            Step::RoundTrip { from, tab, to } => {
                let (source, target) = (window_of(from), window_of(to));
                let end = self.app.registry.windows[&target].tabs.len();
                self.app.transfer_tab(Some(source), tab, Some(target), end).expect("out");
                self.app.transfer_tab(Some(target), end, Some(source), tab).expect("back");
                for id in [source, target] {
                    self.app.registry.windows.get_mut(&id).unwrap().tabs.activate(0);
                }
            }
            Step::Sources { needs_you, bell } => {
                self.app.__test_set_alert_sources(AlertsSettings {
                    needs_you,
                    bell,
                    ..AlertsSettings::default()
                });
            }
            Step::Wait { .. } | Step::Hold => {}
        }
        if !matches!(step, Step::Wait { .. } | Step::Hold) {
            self.app.after_dispatch();
        }
    }

    /// Flush once at the current time and collect what each window said.
    fn flush(&mut self) -> bool {
        let wake = self.app.flush_accessibility(self.start + self.now);
        for (slot, id) in self.windows.clone().iter().enumerate() {
            let now = access(&self.app, *id).delivered_count();
            if now != self.counts[slot] {
                if let Some(said) = announced(&self.app, *id) {
                    self.heard[slot].push(said.text);
                }
                self.counts[slot] = now;
            }
        }
        wake.is_some()
    }
}

/// Whether `step` can run on `model`'s current shape.
fn fits(step: Step, model: &Model) -> bool {
    let tabs = |window: usize| model.windows.get(window).map_or(0, |state| state.tabs.len());
    match step {
        Step::Mark { window, tab, .. } | Step::Visit { window, tab } => tab < tabs(window),
        Step::Move { from, tab, to } => {
            from != to && tab >= 1 && tab < tabs(from) && to < model.windows.len()
        }
        Step::Reorder { window, from, to } => {
            from >= 1 && to >= 1 && from < tabs(window) && to < tabs(window)
        }
        Step::RoundTrip { from, tab, to } => {
            from != to && tab >= 1 && tab < tabs(from) && to < model.windows.len()
        }
        Step::Close { window, tab } => tab >= 1 && tab < tabs(window) && tabs(window) > 2,
        Step::Jump { window } => window < model.windows.len(),
        Step::Sources { .. } | Step::Wait { .. } | Step::Hold => true,
    }
}

/// Run `steps` on windows of `shape` tabs; `Err` names where the App and the model parted.
fn replay(shape: &[usize], steps: &[Step]) -> Result<(), String> {
    let mut model = Model::new(shape);
    let mut real = Real::new(shape);
    let mut hold = false;
    for (at, next) in steps.iter().copied().enumerate() {
        if !fits(next, &model) {
            continue;
        }
        real.apply(next);
        model.apply(next);
        // The agents' states follow the model's, reported as an agent would.
        real.sync_agents(&model);
        real.app.after_dispatch();
        let secs = match next {
            Step::Wait { secs } => secs,
            _ => 0,
        };
        let held = std::mem::replace(&mut hold, matches!(next, Step::Hold));
        if held || matches!(next, Step::Hold) {
            // This step follows a hold, or is one: nothing is flushed until a later step.
            continue;
        }
        for _ in 0..=secs * 2 {
            model.now += 500;
            real.now += Duration::from_millis(500);
            let waiting = real.flush();
            for window in 0..model.windows.len() {
                model.flush(window);
            }
            let model_heard: Vec<Vec<String>> =
                model.windows.iter().map(|window| window.said.clone()).collect();
            if model_heard != real.heard {
                return Err(format!(
                    "heard differs at step {at}\nmodel: {model_heard:?}\napp:   {:?}",
                    real.heard
                ));
            }
            let model_waits = (0..model.windows.len()).any(|window| model.pending(window));
            if model_waits && !waiting {
                return Err(format!("the app has no wake while the model waits, at step {at}"));
            }
        }
    }
    Ok(())
}

/// The shape and steps of the sequence `seed` makes.
fn sequence(seed: u64) -> (Vec<usize>, Vec<Step>) {
    let mut rng = Rng(seed);
    let shape = vec![2 + rng.below(3), 2 + rng.below(3)];
    let mut model = Model::new(&shape);
    let mut steps = Vec::new();
    for _ in 0..STEPS {
        let next = step(&mut rng, &model);
        steps.push(next);
        model.apply(next);
    }
    (shape, steps)
}

/// The fewest of `steps` that still part the App from the model: each step is dropped in turn
/// while the sequence still fails.
fn shrink(shape: &[usize], mut steps: Vec<Step>) -> Vec<Step> {
    let mut index = 0;
    while index < steps.len() {
        let mut fewer = steps.clone();
        fewer.remove(index);
        if replay(shape, &fewer).is_err() {
            steps = fewer;
        } else {
            index += 1;
        }
    }
    steps
}

/// Run the sequence `seed` makes; on a parting, its seed, the fewest steps that still part, and
/// what each side heard.
fn run(seed: u64) -> Result<(), String> {
    let (shape, steps) = sequence(seed);
    replay(&shape, &steps).map_err(|_| {
        let fewest = shrink(&shape, steps);
        let why = replay(&shape, &fewest).err().unwrap_or_default();
        format!("seed {seed:#x}, windows {shape:?}, steps {fewest:?}\n{why}")
    })
}

#[test]
fn the_app_says_what_the_reference_model_says() {
    let base = std::env::var("SONICTERM_MODEL_SEED")
        .ok()
        .and_then(|seed| u64::from_str_radix(seed.trim_start_matches("0x"), 16).ok())
        .unwrap_or(SEED);
    let failures: Vec<String> =
        (0..SEQUENCES).filter_map(|offset| run(base.wrapping_add(offset)).err()).take(3).collect();
    assert!(
        failures.is_empty(),
        "{} sequence(s) parted from the model:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}
