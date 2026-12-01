//! An independent reference model run against the real App over seeded random sequences.
//!
//! The model (`test-fixtures/a11y-model/model.rs.txt`, included below as `model`) was written
//! from the written alerts-and-jumps rule list alone by a worker that never read this crate. It is driven by
//! the same events as the App, and the App is driven only by real inputs: OSC reports from its
//! panes, tab marks, activations, transfers, closes, a failed tear-out, the jump key, native focus
//! edges, reader connections, source reloads and health changes. Nothing on the App side is
//! synced from the model. After every event and every half-second flush, both must have said the
//! same words in each window. While the model waits for something to say, the App's wake must be
//! no later than the model's deadline plus a tolerance. A failing sequence is shrunk to its fewest
//! events and printed with its seed; pinned seeds are rerun first.

use std::time::{Duration, Instant};

use sonicterm_cfg::keymap::Action;
use sonicterm_cfg::status_line::AlertsSettings;
use winit::window::WindowId;

use super::super::accessibility_tests::*;
use super::*;
use crate::app::accessibility::AccessibilityRequest;

/// The independent reference model, included verbatim from its fixture, a byte-for-byte copy of
/// the model worker's output written from `docs/st-1974-model/RULES.md`. By design it is outside
/// the source-size and authored-comment gates: it is reviewed against RULES.md, not authored to
/// repo style, so only the lints it trips are allowed here, each named, and the fixture itself is
/// never edited. Every other default Clippy lint still checks it.
#[allow(
    clippy::doc_lazy_continuation,
    reason = "the fixture's numbered rule docs wrap without Markdown list indentation"
)]
#[allow(
    clippy::min_ident_chars,
    reason = "the fixture uses short binding names such as `mk`, `tb` and `st`"
)]
mod model {
    include!("../../test-fixtures/a11y-model/model.rs.txt");
    include!("accessibility_alerts_harness_view.rs");
}

use model::{Event, Model};

/// The model's view of focus and selection: the focused window, then each window's selected tab
/// and pane (tree order).
fn model_view(model: &Model, windows: usize) -> (Option<usize>, Vec<(Option<u64>, Option<usize>)>) {
    let selected =
        (0..windows).map(|win| (model.selected_tab(win), model.selected_pane(win))).collect();
    (model.focused_window(), selected)
}

/// Sequences per run, events per sequence, and the seed CI starts from.
const SEQUENCES: u64 = 1000;
const EVENTS: usize = 45;
const SEED: u64 = 0x1974_1978;
/// The alerts interval the App applies by default.
const INTERVAL_MS: u64 = 5000;
/// How late the App's wake may be against the model's deadline: the half-second quantum the
/// replay flushes on between wakes.
const WAKE_TOLERANCE: Duration = Duration::from_millis(500);
/// Seeds pinned from review and earlier failures, rerun before the random ones.
const PINNED: &[u64] = &[
    0x185,
    0x146,
    0x2bc,
    0x1280,
    0x12e1,
    0x12f0,
    0x221b,
    0x2243,
    0x2dc1,
    0x2dee,
    0x3aab,
    0x3ae0,
    0x3c12,
    0x43ae,
    0x4402,
    0x61ed,
    0x621a,
    0x7edd,
    0x8085,
    0x8b7a,
    0x9a72,
    0x9c14,
    0x9d54,
    0x9d57,
    0x9d7e,
    0xacea,
    0xacf0,
    0xad74,
    0xc139,
    0xc1b3,
    0xf0dd,
    0xf2d4,
    0x3_14d1,
    0x3_1545,
    0xc1_007e,
    0xc1_0340,
    0xde_ae03,
    0xde_ae42,
    0xde_b0d7,
    // Rule 9a (amended): a jump due at the flush that builds a window's first tree waits for the
    // flush after it (with 0x8b7a, pinned above).
    0x1974_19c6,
    0x1974_1a11,
];
/// The wide sweep's fixed base seeds: each runs `SEQUENCES` sequences from it, so a clean sweep
/// is the same set of sequences on every run and every host.
const SWEEP_BASES: [u64; 20] = [
    0x1, 0x2a3b, 0x5eed, 0x9999, 0xabcd, 0x1234, 0xc0_ffee, 0xde_adbe, 0x77, 0x8888, 0xf00d,
    0x4242, 0x3_1337, 0x2026, 0x1111, 0xbead, 0x7e57, 0x600d, 0x3a3a, 0x1f1f,
];

/// The model for windows of `shape`, with window 0 holding keyboard focus from the start, as
/// SonicTerm's first window does in the App.
fn fresh_model(shape: &[usize]) -> Model {
    let mut model = Model::new(shape, INTERVAL_MS);
    model.apply(Event::Focus { win: 0 });
    model
}

/// A small deterministic generator (SplitMix64).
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
        let bound = u64::try_from(bound.max(1)).unwrap_or(1);
        usize::try_from(self.next() % bound).unwrap_or(0)
    }

    fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

/// The App, with one headless child window per model window, and what each reader heard.
struct Real {
    app: App,
    windows: Vec<WindowId>,
    start: Instant,
    now_ms: u64,
    heard: Vec<Vec<String>>,
    counts: Vec<u64>,
    /// Which windows have a reader now.
    readers: Vec<bool>,
    /// The App's own id of each model tab: model tab `n` is `ids[n - 1]`, as both number tabs in
    /// window order, then tab order.
    ids: Vec<sonicterm_ui::tabs::TabId>,
}

impl Real {
    fn new(shape: &[usize]) -> Self {
        let mut config = sonicterm_cfg::config::Config::default();
        config.status_line.accessibility.announce = vec![
            sonicterm_cfg::status_line::StatusSegmentId::Health,
            sonicterm_cfg::status_line::StatusSegmentId::Alerts,
        ];
        let mut app = App::new(
            sonicterm_cfg::theme::Theme::default(),
            config,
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
        let start = Instant::now();
        // The App's own clock (focus deadlines) reads the harness's time.
        crate::app::redraw::redraw_dispatch_tests::set_fake_now(start);
        app.__test_set_dispatch_clock(crate::app::redraw::redraw_dispatch_tests::fake_now);
        // SonicTerm holds keyboard focus from the start, in its first window, so a jump may bring
        // another window forward; only `Focus` events move it, as only they move the model's.
        if let Some(first) = windows.first() {
            app.handle_window_focus_changed(*first, true);
        }
        // The dispatch that follows the focus tells every bar whether the user sees it.
        app.after_dispatch();
        let _ = app.sync_status_line(start);
        let count = windows.len();
        let ids = windows
            .iter()
            .flat_map(|id| app.registry.windows[id].tabs.tabs().iter().map(|tab| tab.id))
            .collect();
        Self {
            app,
            windows,
            start,
            now_ms: 0,
            heard: vec![Vec::new(); count],
            counts: vec![0; count],
            readers: vec![false; count],
            ids,
        }
    }

    fn now(&self) -> Instant {
        self.start + Duration::from_millis(self.now_ms)
    }

    /// Set the harness clock to `millis`, the App's own clock with it; like the platform's clock
    /// it never goes backward (A22), so an earlier time leaves it where it is.
    fn set_clock(&mut self, millis: u64) {
        self.now_ms = self.now_ms.max(millis);
        crate::app::redraw::redraw_dispatch_tests::set_fake_now(self.now());
    }

    /// The window holding model tab `tab` and its position there, found by the App's own tab id.
    fn find(&self, tab: u64) -> Option<(usize, usize)> {
        let wanted = *self.ids.get(usize::try_from(tab).ok()?.checked_sub(1)?)?;
        self.windows.iter().enumerate().find_map(|(win, id)| {
            let window = self.app.registry.windows.get(id)?;
            window.tabs.index_of(wanted).map(|index| (win, index))
        })
    }

    /// The model tab id of the App's tab `id`.
    fn model_tab(&self, id: sonicterm_ui::tabs::TabId) -> Option<u64> {
        let index = self.ids.iter().position(|held| *held == id)?;
        u64::try_from(index + 1).ok()
    }

    /// Where the App's keyboard focus, selected tabs and selected panes are, as the model's view
    /// reports them: the focused window, then each window's selected tab and pane (tree order).
    fn view(&self) -> (Option<usize>, Vec<(Option<u64>, Option<usize>)>) {
        let focus = self
            .app
            .focus_report_keyboard_window()
            .and_then(|focused| self.windows.iter().position(|id| *id == focused));
        let selected = self
            .windows
            .iter()
            .map(|id| {
                let Some(window) = self.app.registry.windows.get(id) else { return (None, None) };
                let Some(tab) = window.tabs.active() else { return (None, None) };
                let state = window.tab_states.get(window.tabs.active_index());
                let pane = state.and_then(|state| {
                    state.tree.leaves().iter().position(|leaf| *leaf == state.active_pane)
                });
                (self.model_tab(tab.id), pane)
            })
            .collect();
        (focus, selected)
    }

    /// Give the tab at position `index` of `win` exactly `count` panes in tree order: new splits
    /// go after the last pane, and the panes past `count` close; the active pane is clamped to
    /// the last pane, as the model's `Panes` is.
    fn set_panes(&mut self, win: usize, index: usize, count: usize) {
        let id = self.windows[win];
        loop {
            let leaves = self.app.registry.windows[&id].tab_states[index].tree.leaves();
            if leaves.len() >= count {
                break;
            }
            let parser = std::sync::Arc::new(parking_lot::Mutex::new(
                sonicterm_vt::vt::Parser::new_with_staging_pool(
                    sonicterm_grid::grid::Grid::new(80, 24),
                    None,
                    std::sync::Arc::clone(&self.app.capture_staging_pool),
                ),
            ));
            let state = crate::app::PaneState::new_with_media_pool(
                parser,
                None,
                &self.app.inline_media_pool,
            );
            let new_id = crate::app::next_pane_id();
            let window = self.app.registry.windows.get_mut(&id).unwrap();
            let last = *leaves.last().unwrap();
            let right = sonicterm_cfg::keymap::Direction::Right;
            assert!(window.tab_states[index].tree.split(last, right, new_id));
            window.panes.attach_new(new_id, state);
        }
        loop {
            let window = self.app.registry.windows.get_mut(&id).unwrap();
            let leaves = window.tab_states[index].tree.leaves();
            if leaves.len() <= count {
                break;
            }
            let gone = *leaves.last().unwrap();
            assert!(window.tab_states[index].tree.close(gone));
            let detached = window.panes.detach(gone);
            if window.tab_states[index].active_pane == gone {
                window.tab_states[index].active_pane = leaves[count - 1];
            }
            if let Some(detached) = detached {
                self.app.retire_pane(detached);
            }
        }
    }

    /// Give window `win` native focus, as the platform does: every other window blurs first.
    fn focus_only(&mut self, win: usize) {
        let Some(id) = self.live(win) else {
            // When: window `win` closed or never existed, nothing can take focus, so nothing
            // blurs either.
            return;
        };
        for (slot, id) in self.windows.clone().iter().enumerate() {
            if slot != win && self.app.registry.windows.contains_key(id) {
                self.app.handle_window_focus_changed(*id, false);
            }
        }
        self.app.handle_window_focus_changed(id, true);
    }

    /// The App's id of model window `win` while it is open; `None` for a closed or unknown one.
    fn live(&self, win: usize) -> Option<WindowId> {
        self.windows.get(win).copied().filter(|id| self.app.registry.windows.contains_key(id))
    }

    /// Report `needs` (blocked) or working from the agent in pane `pane` (tree order) of the tab
    /// at position `index` of `win`; a pane the tab no longer has reports nothing.
    fn agent(&mut self, win: usize, index: usize, pane: usize, needs: bool) {
        let bytes: &[u8] = if needs {
            b"\x1b]7501;state=blocked:kind=permission\x07"
        } else {
            b"\x1b]7501;state=working\x07"
        };
        self.output(win, index, pane, &[(bytes, self.now())]);
    }

    /// Feed `batches` of bytes, each read at its time, into pane `pane` (tree order) of the tab at
    /// position `index` of `win`, as its VT worker does: parse and publish each batch, hand the App
    /// the program events it sent, then service the pane's output event as the event loop does.
    /// A pane the tab no longer has gets nothing.
    fn output(&mut self, win: usize, index: usize, pane: usize, batches: &[(&[u8], Instant)]) {
        let id = self.windows[win];
        let leaves = self.app.registry.windows[&id].tab_states[index].tree.leaves();
        let Some(pane_id) = leaves.get(pane).copied() else { return };
        let mut events = Vec::new();
        {
            let held = &self.app.registry.windows[&id].panes[&pane_id];
            *held.redraw_target.lock() = Some(id);
            let handles =
                crate::app::spawn_pane::PaneVtHandles::from_pane_state(held).with_pane_id(pane_id);
            let mut started = None;
            let mut latch = crate::app::spawn_pane::SyncLatch::default();
            for (bytes, at) in batches {
                crate::app::spawn_pane::publish_pane_vt_batch_with(
                    &handles,
                    *bytes,
                    None,
                    &mut started,
                    &mut latch,
                    |_| None,
                    |event| events.push(event),
                    || *at,
                    |_| {},
                );
            }
        }
        for event in events {
            match event {
                crate::app::UserEvent::ProgramStatus { pane_id, summary, .. } => {
                    self.app.note_program_status(pane_id, summary);
                }
                event @ (crate::app::UserEvent::ProgramNotify { .. }
                | crate::app::UserEvent::ProgramProgress { .. }) => {
                    self.app.handle_program_event(event);
                }
                _ => {}
            }
        }
        let event = crate::app::output_event::OutputEvent::Pane { window_id: id, pane_id };
        self.app.service_output_event(event, self.now());
    }

    /// Apply `event` to the App through real inputs; model tab ids are mapped to where the App's
    /// own tab ids are now.
    fn apply(&mut self, event: &Event) {
        match event.clone() {
            Event::Clock { ms: millis } => self.set_clock(millis),
            Event::Bell { tab } => {
                if let Some((win, index)) = self.find(tab) {
                    self.output(win, index, 0, &[(b"\x07", self.now())]);
                }
            }
            Event::Notify { tab } => {
                if let Some((win, index)) = self.find(tab) {
                    // OSC 9 and OSC 777 notify alike are program notifications.
                    let bytes: &[u8] = if tab % 2 == 0 {
                        b"\x1b]9;build done\x07"
                    } else {
                        b"\x1b]777;notify;build;done\x07"
                    };
                    self.output(win, index, 0, &[(bytes, self.now())]);
                }
            }
            Event::Finished { tab, secs } => {
                if let Some((win, index)) = self.find(tab) {
                    // A shell-integrated command that ran `secs` seconds: its start, then its end now.
                    // The prompt markers (A, B) are left out: an admitted prompt start ends the
                    // pane's agent records, which the model's finish does not.
                    let now = self.now();
                    let began = now.checked_sub(Duration::from_secs(secs)).unwrap_or(now);
                    let start: &[u8] = b"\x1b]133;C\x07";
                    let end: &[u8] = b"\x1b]133;D;0\x07";
                    self.output(win, index, 0, &[(start, began), (end, now)]);
                }
            }
            Event::Agent { tab, needs } => {
                if let Some((win, index)) = self.find(tab) {
                    self.agent(win, index, 0, needs);
                }
            }
            Event::PaneAgent { tab, pane, needs } => {
                if let Some((win, index)) = self.find(tab) {
                    self.agent(win, index, pane, needs);
                }
            }
            Event::Panes { tab, count } => {
                if let Some((win, index)) = self.find(tab) {
                    self.set_panes(win, index, count.max(1));
                }
            }
            Event::ActivatePane { tab, pane } => {
                if let Some((win, index)) = self.find(tab) {
                    let id = self.windows[win];
                    let state = &mut self.app.registry.windows.get_mut(&id).unwrap().tab_states;
                    let leaves = state[index].tree.leaves();
                    if let Some(pane) = leaves.get(pane) {
                        state[index].active_pane = *pane;
                    }
                }
            }
            Event::Covered { win, covered } => {
                // Covered is the platform's occlusion report for the window.
                if let Some(id) = self.live(win) {
                    self.app.handle_window_occlusion(id, covered);
                }
            }
            Event::Activate { tab } => {
                if let Some((win, index)) = self.find(tab) {
                    let id = self.windows[win];
                    self.app.registry.windows.get_mut(&id).unwrap().tabs.activate(index);
                }
            }
            Event::Move { tab, to, index } => {
                if let Some((win, from)) = self.find(tab) {
                    let source = self.windows[win];
                    if win == to {
                        // A drag within the window reorders the tab and selects it.
                        let window = self.app.registry.windows.get_mut(&source).unwrap();
                        let index = index.min(window.tabs.len().saturating_sub(1));
                        window.reorder_tab(from, index);
                        window.tabs.activate(index);
                    } else if let Some(target) = self.live(to) {
                        let _ = self.app.transfer_tab(Some(source), from, Some(target), index);
                    }
                }
            }
            Event::Reorder { tab, index } => {
                if let Some((win, from)) = self.find(tab) {
                    let id = self.windows[win];
                    let window = self.app.registry.windows.get_mut(&id).unwrap();
                    let active = window.tabs.active().map(|held| held.id);
                    window.reorder_tab(from, index);
                    // The active tab stays the same tab.
                    if let Some(position) = active.and_then(|held| window.tabs.index_of(held)) {
                        window.tabs.activate(position);
                    }
                }
            }
            Event::Close { tab } => {
                if let Some((win, index)) = self.find(tab) {
                    let _ = self.app.close_tab_at_in_child(self.windows[win], index);
                }
            }
            Event::FailedTearOut { tab } => {
                if let Some((win, index)) = self.find(tab) {
                    let _ = self.app.tear_out_from_child_with_installer(
                        self.windows[win],
                        index,
                        crate::app::tear_out::fail_without_destination,
                    );
                }
            }
            Event::Jump { win } => {
                if let Some(id) = self.live(win) {
                    let _ = self.app.run_action_for_window(&Action::FocusNextNeedsYou, id);
                }
            }
            Event::Focus { win } => self.focus_only(win),
            Event::Reader { win, on } => {
                let Some(id) = self.live(win) else { return };
                if self.readers[win] != on {
                    let request = if on {
                        AccessibilityRequest::InitialTree
                    } else {
                        AccessibilityRequest::Deactivated
                    };
                    self.app.handle_accessibility_request(id, request);
                    self.readers[win] = on;
                }
            }
            Event::Sources { bell, notify, finished, needs_you } => {
                self.app.__test_set_alert_sources(AlertsSettings {
                    bell,
                    notify,
                    finished,
                    needs_you,
                    ..AlertsSettings::default()
                });
            }
            Event::Health { text, .. } => {
                // The App's health is app-wide; the harness applies one state to every window,
                // through the reload results and the render path that word it.
                let health = HEALTH.iter().find(|health| health.text == text.as_deref());
                let Some(health) = health else { return };
                let failure =
                    |reason: Option<&str>| reason.map(|reason| anyhow::anyhow!("{reason}"));
                self.app.set_config_reload_error(failure(health.config).as_ref());
                self.app.set_theme_reload_error(failure(health.theme).as_ref());
                self.app.status_line.render_override = health.render;
            }
        }
        self.app.after_dispatch();
    }

    /// Flush the App at the current time: its wake, and how many deliveries each window made, with
    /// the words of the last one heard.
    fn flush(&mut self) -> (Option<Instant>, Vec<(u64, Option<String>)>) {
        let wake = self.app.flush_accessibility(self.now());
        let mut deliveries = Vec::new();
        for (slot, id) in self.windows.clone().iter().enumerate() {
            let Some(state) = self.app.accessibility.get(id) else {
                deliveries.push((0, None));
                continue;
            };
            let now = state.delivered_count();
            let delta = now.saturating_sub(self.counts[slot]);
            let said =
                (delta > 0).then(|| announced(&self.app, *id).map(|said| said.text)).flatten();
            if let Some(said) = &said {
                self.heard[slot].push(said.clone());
            }
            self.counts[slot] = now;
            deliveries.push((delta, said));
        }
        (wake, deliveries)
    }
}

/// One health state the App can be in, the words it says for it, and its reload and render
/// inputs. The model is given these exact words, so health compares exactly, like alerts.
#[derive(Clone, Copy)]
struct Health {
    text: Option<&'static str>,
    error: bool,
    config: Option<&'static str>,
    theme: Option<&'static str>,
    render: Option<sonicterm_ui::status_line::RenderHealth>,
}

/// The health states the generator draws from: nothing wrong, three distinct errors, two distinct
/// warnings, and an error with a warning.
const HEALTH: [Health; 7] = {
    use sonicterm_ui::status_line::RenderHealth::{SoftwareForced, SoftwareGdi};
    let fine = Health { text: None, error: false, config: None, theme: None, render: None };
    [
        fine,
        Health {
            text: Some("Error: Health Config error"),
            error: true,
            config: Some("bad key"),
            ..fine
        },
        Health {
            text: Some("Error: Health Config line 3"),
            error: true,
            config: Some("at line 3"),
            ..fine
        },
        Health {
            text: Some("Error: Health Theme line 7"),
            error: true,
            theme: Some("at line 7"),
            ..fine
        },
        Health {
            text: Some("Warning: Health Render software (forced)"),
            render: Some(SoftwareForced),
            ..fine
        },
        Health {
            text: Some("Warning: Health Render software (GDI)"),
            render: Some(SoftwareGdi),
            ..fine
        },
        Health {
            text: Some("Error: Health Config error, Render software (GDI)"),
            error: true,
            config: Some("bad key"),
            render: Some(SoftwareGdi),
            ..fine
        },
    ]
};

/// An A22 input the model ignores: a clock that goes backward, a window that does not exist, or
/// a tab that does not exist.
fn ignored(rng: &mut Rng, clock: u64, windows: usize) -> Event {
    let (win, tab) = (windows + 5, 999);
    match rng.below(6) {
        0 => Event::Clock { ms: clock.saturating_sub(700) },
        1 => Event::Jump { win },
        2 => Event::Reader { win, on: true },
        3 => Event::Move { tab: 1, to: win, index: 0 },
        4 => Event::Bell { tab },
        _ => Event::Agent { tab, needs: true },
    }
}

/// A random event valid for `model`, from the families the review named.
fn event(rng: &mut Rng, model: &Model, clock: &mut u64, windows: usize) -> Event {
    let tabs: Vec<u64> = (0..windows).flat_map(|win| model.tabs(win)).collect();
    let any_tab = |rng: &mut Rng| tabs[rng.below(tabs.len())];
    let any_win = |rng: &mut Rng| rng.below(windows);
    if tabs.is_empty() {
        *clock += 500;
        return Event::Clock { ms: *clock };
    }
    match rng.below(24) {
        0..=2 => Event::Bell { tab: any_tab(rng) },
        3 => Event::Notify { tab: any_tab(rng) },
        4 => Event::Finished {
            tab: any_tab(rng),
            secs: 10 + u64::try_from(rng.below(200)).unwrap_or(0),
        },
        5 | 6 => Event::Agent { tab: any_tab(rng), needs: !rng.chance(3) },
        7 | 8 => Event::Activate { tab: any_tab(rng) },
        9 => Event::Move { tab: any_tab(rng), to: any_win(rng), index: rng.below(4) },
        10 => Event::Reorder { tab: any_tab(rng), index: rng.below(4) },
        11 if tabs.len() > 3 => Event::Close { tab: any_tab(rng) },
        12 => Event::FailedTearOut { tab: any_tab(rng) },
        13 | 14 => Event::Jump { win: any_win(rng) },
        15 => Event::Focus { win: any_win(rng) },
        16 => Event::Reader { win: any_win(rng), on: !rng.chance(4) },
        17 if rng.chance(2) => Event::Sources {
            bell: !rng.chance(3),
            notify: !rng.chance(4),
            finished: !rng.chance(4),
            needs_you: !rng.chance(3),
        },
        // Reload errors are said assertively, render warnings politely, recovery once cleared.
        18 if rng.chance(2) => {
            let health = &HEALTH[rng.below(HEALTH.len())];
            Event::Health { win: 0, text: health.text.map(str::to_owned), error: health.error }
        }
        19 if rng.chance(4) => ignored(rng, *clock, windows),
        // Rule 10 by pane and A7: splits, a split's agent, and the active split.
        20 => Event::Panes { tab: any_tab(rng), count: 1 + rng.below(3) },
        21 => Event::PaneAgent { tab: any_tab(rng), pane: rng.below(3), needs: !rng.chance(3) },
        22 => Event::ActivatePane { tab: any_tab(rng), pane: rng.below(3) },
        // Visible: a covered or minimized window shows nothing.
        23 => Event::Covered { win: any_win(rng), covered: rng.chance(2) },
        _ => {
            *clock += 500 * (1 + u64::try_from(rng.below(12)).unwrap_or(0));
            Event::Clock { ms: *clock }
        }
    }
}

/// One input of a sequence, and whether the App and the model flush after it. A clock event
/// always flushes, at each wake it reaches.
#[derive(Clone, Debug)]
struct Step {
    event: Event,
    flush: bool,
}

/// `events`, each followed by a flush.
fn flushed(events: &[Event]) -> Vec<Step> {
    events.iter().map(|event| Step { event: event.clone(), flush: true }).collect()
}

/// Mixed into a seed for the batch sizes, so batching never changes which events a seed makes.
const BATCH_SALT: u64 = 0xBA7C_4E55;

/// The shape and steps of the sequence `seed` makes: its events come in batches of one to four
/// between flushes, as several inputs can reach the App before its next flush.
fn sequence(seed: u64) -> (Vec<usize>, Vec<Step>) {
    let mut rng = Rng(seed);
    let windows = 1 + rng.below(3);
    let shape: Vec<usize> = (0..windows).map(|_| 2 + rng.below(3)).collect();
    let mut model = fresh_model(&shape);
    let mut clock = 0;
    let mut events = vec![Event::Reader { win: 0, on: true }];
    if windows > 1 && rng.chance(2) {
        events.push(Event::Reader { win: 1, on: true });
    }
    for event in &events {
        model.apply(event.clone());
    }
    let mut steps = flushed(&events);
    let mut batch = Rng(seed ^ BATCH_SALT);
    let mut left = 1 + batch.below(4);
    for _ in 0..EVENTS {
        let next = event(&mut rng, &model, &mut clock, windows);
        if let Event::Health { text, error, .. } = &next {
            for win in 0..windows {
                model.apply(Event::Health { win, text: text.clone(), error: *error });
            }
        } else {
            model.apply(next.clone());
        }
        left -= 1;
        let flush = left == 0 || matches!(next, Event::Clock { .. });
        if flush {
            let _ = model.flush();
            left = 1 + batch.below(4);
        }
        steps.push(Step { event: next, flush });
    }
    (shape, steps)
}

/// Run `events` on both sides; `Err` names where they parted.
fn replay(shape: &[usize], events: &[Step]) -> Result<(), String> {
    replay_real(shape, events).map(|_| ())
}

/// As [`replay`], returning the App side, with what each of its readers heard, once both agree.
fn replay_real(shape: &[usize], events: &[Step]) -> Result<Real, String> {
    let mut model = fresh_model(shape);
    let mut real = Real::new(shape);
    let mut model_heard: Vec<Vec<String>> = vec![Vec::new(); shape.len()];
    for (at, Step { event: next, flush }) in events.iter().enumerate() {
        if let Event::Jump { win } = next {
            // A key is pressed in a window that has focus: when none has it (the focused one
            // closed), that window's focus gain comes first, on both sides alike.
            if real.app.focus_report_keyboard_window().is_none() && real.live(*win).is_some() {
                let focus = Event::Focus { win: *win };
                real.apply(&focus);
                model.apply(focus);
            }
        }
        // The clock both sides were last stepped to, before this event moves it.
        let previous = real.now_ms;
        if !matches!(next, Event::Clock { .. }) {
            // A clock event is stepped by the flushes below, so the App's clock moves forward
            // through every wake on the way.
            real.apply(next);
        }
        match next {
            Event::Clock { .. } => {
                // A clock event is stepped below, on both sides alike.
            }
            Event::Health { text, error, .. } => {
                // The App's health is app-wide, so every window's state changes alike.
                for win in 0..shape.len() {
                    model.apply(Event::Health { win, text: text.clone(), error: *error });
                }
            }
            _ => model.apply(next.clone()),
        }
        if matches!(next, Event::Jump { .. }) {
            // Rule 10 and A7: a jump lands on the same window, tab and pane on both sides.
            let (app, expected) = (real.view(), model_view(&model, shape.len()));
            if app != expected {
                return Err(format!(
                    "view differs after event {at} ({next:?}): (focus, [(tab, pane)])\nmodel: {expected:?}\napp:   {app:?}"
                ));
            }
        }
        if !*flush && !matches!(next, Event::Clock { .. }) {
            // The next input of this batch reaches the App before its flush.
            continue;
        }
        // Flush every half second up to the next event's time, or once for a non-clock event.
        let target = match next {
            Event::Clock { ms: millis } => (*millis).max(previous),
            _ => real.now_ms,
        };
        let mut tick = if matches!(next, Event::Clock { .. }) { previous } else { target };
        loop {
            tick = tick.min(target);
            real.set_clock(tick);
            model.apply(Event::Clock { ms: tick });
            let (wake, deliveries) = real.flush();
            let mut said: Vec<Vec<String>> = vec![Vec::new(); shape.len()];
            for (win, text) in model.flush() {
                said[win].push(text);
            }
            // Rule 15: each flush delivers exactly as many announcements, per window, as the
            // model says, and the last words heard are the model's last, in order.
            for (win, words) in said.into_iter().enumerate() {
                let (delta, last) = &deliveries[win];
                if *delta != u64::try_from(words.len()).unwrap_or(u64::MAX)
                    || *last != words.last().cloned()
                {
                    return Err(format!(
                        "delivery differs at event {at} ({next:?}), t={tick}ms, window {win}\nmodel: {words:?}\napp:   {delta} delivery(ies), last {last:?}"
                    ));
                }
                model_heard[win].extend(words);
            }
            if model_heard != real.heard {
                return Err(format!(
                    "heard differs at event {at} ({next:?}), t={tick}ms\nmodel: {model_heard:?}\napp:   {:?}",
                    real.heard
                ));
            }
            // Rule 18: while the model waits to say something in a window with a reader, the
            // App wakes by that deadline within the quantum; while it waits for nothing, the App
            // reports no wake at all.
            let deadlines: Vec<(usize, u64)> = model
                .wake()
                .into_iter()
                .filter(|(win, _)| real.readers.get(*win).copied().unwrap_or(false))
                .filter_map(|(win, deadline)| deadline.map(|deadline| (win, deadline)))
                .collect();
            let woken = wake.map(|wake| wake.duration_since(real.start).as_millis());
            if deadlines.is_empty() && wake.is_some() {
                return Err(format!(
                    "wake at event {at} ({next:?}), t={tick}ms: the model waits for nothing, app wakes {woken:?}"
                ));
            }
            for (win, deadline) in deadlines {
                let due = real.start + Duration::from_millis(deadline) + WAKE_TOLERANCE;
                if wake.is_none_or(|wake| wake > due) {
                    return Err(format!(
                        "wake at event {at} ({next:?}), t={tick}ms: model says window {win} by {deadline}ms, app wakes {woken:?}"
                    ));
                }
            }
            if tick >= target {
                break;
            }
            // The next flush is at the App's own wake when it comes before the next quantum.
            let asked = woken.and_then(|at| u64::try_from(at).ok()).filter(|at| *at > tick);
            tick = asked.map_or(tick + 500, |at| at.min(tick + 500));
        }
    }
    Ok(real)
}

/// The fewest of `events` that still part the two sides.
fn shrink(shape: &[usize], mut events: Vec<Step>) -> Vec<Step> {
    let mut index = 0;
    while index < events.len() {
        let mut fewer = events.clone();
        fewer.remove(index);
        if replay(shape, &fewer).is_err() {
            events = fewer;
        } else {
            index += 1;
        }
    }
    events
}

fn run(seed: u64) -> Result<(), String> {
    let (shape, events) = sequence(seed);
    replay(&shape, &events).map_err(|_| {
        let fewest = shrink(&shape, events);
        let why = replay(&shape, &fewest).err().unwrap_or_default();
        format!("seed {seed:#x}, windows {shape:?}, events {fewest:?}\n{why}")
    })
}

/// The wide sweep: every fixed base in `SWEEP_BASES`, 20,000 sequences in all. It takes minutes,
/// so it runs in its own gate step (`--ignored`), not with the unit tests.
#[test]
#[ignore = "the wide model sweep; run by the a11y-model-sweep gate step"]
fn the_app_says_what_the_model_says_over_the_wide_sweep() {
    let failures: Vec<String> = SWEEP_BASES
        .iter()
        .flat_map(|base| (0..SEQUENCES).map(move |offset| base.wrapping_add(offset)))
        .filter_map(|seed| run(seed).err())
        .take(3)
        .collect();
    assert!(
        failures.is_empty(),
        "{} sequence(s) parted from the model:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The App and the independent model say the same words over the pinned seeds and the CI base's
/// 1,000 sequences.
#[test]
fn the_app_says_what_the_independent_model_says() {
    let base = std::env::var("SONICTERM_MODEL_SEED")
        .ok()
        .and_then(|seed| u64::from_str_radix(seed.trim_start_matches("0x"), 16).ok())
        .unwrap_or(SEED);
    // `SONICTERM_MODEL_ONLY` runs the one seed `SONICTERM_MODEL_SEED` names, for a trace.
    let count = if std::env::var_os("SONICTERM_MODEL_ONLY").is_some() { 1 } else { SEQUENCES };
    let pinned = if count == 1 { &[][..] } else { PINNED };
    let seeds = pinned.iter().copied().chain((0..count).map(|offset| base.wrapping_add(offset)));
    let failures: Vec<String> = seeds.filter_map(|seed| run(seed).err()).take(3).collect();
    assert!(
        failures.is_empty(),
        "{} sequence(s) parted from the model:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// Step both sides through `event`, then flush once at the harness's time; the App's wake and the
/// model's deadline for window 0, in milliseconds since the start.
fn wake_after(real: &mut Real, model: &mut Model, event: Event) -> (Option<u128>, Option<u64>) {
    real.apply(&event);
    model.apply(event);
    model.apply(Event::Clock { ms: real.now_ms });
    let (wake, _) = real.flush();
    let _ = model.flush();
    let app = wake.map(|wake| wake.duration_since(real.start).as_millis());
    let deadline = model.wake().into_iter().find(|(win, _)| *win == 0).and_then(|(_, at)| at);
    (app, deadline)
}

/// While an announcement waits, the App's wake is its interval or spacing deadline exactly, never
/// later (an App that woke a day late would leave it unsaid); with nothing waiting, no wake is
/// reported at all.
#[test]
fn the_wake_is_the_deadline_while_something_waits_and_none_otherwise() {
    let shape = [3];
    let mut real = Real::new(&shape);
    let mut model = fresh_model(&shape);
    let tabs = model.tabs(0);
    let health = Event::Health { win: 0, text: HEALTH[1].text.map(str::to_owned), error: true };
    // Each step and the wake both sides must report after it, with what has been heard by then.
    let steps = [
        (Event::Reader { win: 0, on: true }, None, 0),
        (Event::Bell { tab: tabs[1] }, None, 1),
        (Event::Clock { ms: 1000 }, None, 1),
        // A second alert waits for the alerts interval since the first.
        (Event::Bell { tab: tabs[2] }, Some(INTERVAL_MS), 1),
        (Event::Clock { ms: INTERVAL_MS }, None, 2),
        (Event::Clock { ms: INTERVAL_MS + 100 }, None, 2),
        // Health waits for the spacing since the alert was said.
        (health, Some(INTERVAL_MS + 500), 2),
        (Event::Clock { ms: INTERVAL_MS + 500 }, None, 3),
    ];
    for (at, (event, expected, heard)) in steps.into_iter().enumerate() {
        let (app, deadline) = wake_after(&mut real, &mut model, event);
        assert_eq!(deadline, expected, "the model's deadline after step {at}");
        assert_eq!(app, expected.map(u128::from), "the App's wake after step {at}");
        assert_eq!(real.heard[0].len(), heard, "what was heard after step {at}: {:?}", real.heard);
    }
}

/// Rule 1 (visible): the active tab of a window without keyboard focus is not visible, so a bell
/// there marks it like a background tab and its reader hears it; both sides agree.
#[test]
fn a_bell_on_the_active_tab_of_an_unfocused_window_is_marked_and_said() {
    let shape = [2, 2];
    let tabs = fresh_model(&shape).tabs(1);
    let events = [
        Event::Reader { win: 1, on: true },
        Event::Bell { tab: tabs[0] },
        Event::Clock { ms: 6000 },
    ];
    let real = replay_real(&shape, &flushed(&events)).unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(real.heard[1], ["Alerts tab 1: bell"], "{:?}", real.heard);
}

/// A14 and rule 13: a jump into another window activates its tab at the press, but the visit
/// waits for that window's focus. With no focus, the pressed window hears the fallback once and
/// the other window's bell mark stays drawn; both sides agree.
#[test]
fn a_cross_window_jump_without_focus_keeps_the_marks_and_says_the_fallback_once() {
    let shape = [1, 2];
    let tabs = fresh_model(&shape).tabs(1);
    let events = [
        Event::Reader { win: 0, on: true },
        Event::Bell { tab: tabs[1] },
        Event::Jump { win: 0 },
        Event::Clock { ms: 9000 },
    ];
    let real = replay_real(&shape, &flushed(&events)).unwrap_or_else(|why| panic!("{why}"));
    let fallback = "Could not bring the window forward: tab 2 bell";
    assert_eq!(real.heard[0], [fallback], "{:?}", real.heard);
    let other = &real.app.registry.windows[&real.windows[1]].tabs;
    assert_eq!(other.active_index(), 1, "the tab was activated at the press");
    assert!(other.tabs()[1].marks.bell, "the mark stays without a visit");
}
