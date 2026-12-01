//! Pins the second review cycle's mark and jump defects, each as one named test: a late focus
//! still falls back, an uncovered pane acknowledges its done, a bell marks only when it arrives,
//! a tab selected unseen keeps its command end, a torn-out tab keeps its marks until shown, a
//! promoted spare keeps its health baseline, a closed jump tab reports no wake, and neither does
//! a jump whose fallback no reader would say.

use std::time::{Duration, Instant};

use sonicterm_cfg::keymap::Action;
use winit::window::WindowId;

use super::*;
use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now};
use crate::app::AccessibilityRequest;

const BLOCKED: &[u8] = b"\x1b]7501;state=blocked:kind=permission\x07";
const DONE: &[u8] = b"\x1b]7501;state=done\x07";

/// Hand `pane_id` an OSC 7501 report as its VT worker and the event loop do.
fn report(app: &mut App, pane_id: u64, bytes: &[u8]) {
    let summary = {
        let pane = app.registry.pane_mut(pane_id).expect("live pane");
        let events = pane.parser.lock().advance(bytes);
        events.into_iter().rev().find_map(|event| match event {
            sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
    };
    app.note_program_status(pane_id, summary.expect("a summary"));
}

/// The pane of tab `tab` in `window_id`.
fn pane_of(app: &App, window_id: WindowId, tab: usize) -> u64 {
    app.registry.windows[&window_id].tab_states[tab].active_pane
}

/// Window `titles` as a headless child, tab 1 active, laid out, with a window number.
fn child(app: &mut App, titles: &[&str]) -> WindowId {
    let id = app.__test_seed_child_window(titles);
    app.registry.window_keys.intern(id);
    let window = app.registry.windows.get_mut(&id).unwrap();
    window.test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
    window.tabs.activate(0);
    id
}

/// An app on the fake dispatch clock with windows A and B of `titles`, A holding keyboard focus,
/// and a reader on each; returns the start instant.
fn two_windows(a_titles: &[&str], b_titles: &[&str]) -> (App, WindowId, WindowId, Instant) {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let start = Instant::now();
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let first = child(&mut app, a_titles);
    let second = child(&mut app, b_titles);
    app.handle_window_focus_changed(first, true);
    app.after_dispatch();
    let _ = app.sync_status_line(start);
    for window_id in [first, second] {
        app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
        let _ = app.flush_accessibility(start);
    }
    (app, first, second, start)
}

/// How many announcements `window_id`'s reader has had.
fn delivered(app: &App, window_id: WindowId) -> u64 {
    app.accessibility.get(&window_id).map_or(0, |state| state.delivered_count())
}

/// Everything each reader of `windows` hears from `from` for a minute, flushing every second.
fn heard_for_a_minute(app: &mut App, windows: &[WindowId], from: Instant) -> Vec<(usize, String)> {
    let mut heard = Vec::new();
    let mut counts: Vec<u64> = windows.iter().map(|id| delivered(app, *id)).collect();
    for second in 1..=60 {
        set_fake_now(from + Duration::from_secs(second));
        let _ = app.flush_accessibility(from + Duration::from_secs(second));
        for (slot, id) in windows.iter().enumerate() {
            let now = delivered(app, *id);
            if now != counts[slot] {
                // When: `delivered_count` moved, a new announcement was put on the node.
                let said = app.accessibility[id].announced_text();
                heard.extend(said.map(|said| (slot, said)));
                counts[slot] = now;
            }
        }
    }
    heard
}

/// The words window `slot` heard.
fn words(heard: &[(usize, String)], slot: usize) -> Vec<&str> {
    heard.iter().filter(|(at, _)| *at == slot).map(|(_, text)| text.as_str()).collect()
}

/// Two windows where B's already-active tab 2 needs the user, everything so far heard, and a jump
/// pressed in A at the returned instant.
fn jumped_to_second() -> (App, WindowId, WindowId, Instant) {
    let (mut app, first, second, start) = two_windows(&["front"], &["x", "agent"]);
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    let pane = pane_of(&app, second, 1);
    report(&mut app, pane, BLOCKED);
    let _ = heard_for_a_minute(&mut app, &[first, second], start);
    let pressed = start + Duration::from_secs(60);
    set_fake_now(pressed);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, first));
    (app, first, second, pressed)
}

/// Rule 13: focus that arrives 1 ms after the 2 s wait, before any flush has fallen back, does
/// not confirm the jump, and the pressed window still hears the fallback once.
#[test]
fn focus_just_after_the_wait_still_says_the_fallback_once() {
    let (mut app, first, second, pressed) = jumped_to_second();
    set_fake_now(pressed + Duration::from_millis(2_001));
    app.handle_window_focus_changed(first, false);
    app.handle_window_focus_changed(second, true);
    app.after_dispatch();
    let heard = heard_for_a_minute(&mut app, &[first, second], pressed);
    assert_eq!(
        words(&heard, 0),
        ["Could not bring the window forward: tab 2 needs you"],
        "the pressed window: {heard:?}"
    );
    assert!(words(&heard, 1).is_empty(), "the target says nothing: {heard:?}");
}

/// Refresh `window`'s tab markers as a frame does and return them in tab order.
fn markers(app: &mut App, window: WindowId) -> Vec<Option<sonicterm_ui::tabs::StatusMarker>> {
    let state = app.registry.windows.get_mut(&window).expect("window");
    crate::app::privilege::refresh_window_agent_tabs(
        &mut state.tabs,
        &state.tab_states,
        &state.panes,
    );
    state.tabs.tabs().iter().map(|tab| tab.status).collect()
}

/// A focused child window of `titles` with tab 1 active and every alert source listed.
fn focused_window(app: &mut App, titles: &[&str]) -> WindowId {
    let id = child(app, titles);
    app.registry.windows.get_mut(&id).unwrap().alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings::default());
    app.handle_window_focus_changed(id, true);
    app.after_dispatch();
    id
}

/// A headless App with default settings.
fn plain_app() -> App {
    App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    )
}

/// Parse `bytes` in `pane_id` as its VT worker does, then service its output event.
fn output(app: &mut App, window_id: WindowId, pane_id: u64, bytes: &[u8]) {
    let handles = crate::app::spawn_pane::PaneVtHandles::from_pane_state(
        &app.registry.windows[&window_id].panes[&pane_id],
    );
    crate::app::spawn_pane::process_pane_vt_batch_and_publish(
        &handles,
        bytes,
        None,
        &mut None,
        &mut crate::app::spawn_pane::SyncLatch::default(),
        None,
        |_| {},
    );
    let event = crate::app::output_event::OutputEvent::Pane { window_id, pane_id };
    app.service_output_event(event, Instant::now());
}

/// S1: a done reported in the active pane of the focused window while it is covered marks it,
/// and uncovering the window, with no focus edge, shows the pane again and acknowledges it.
#[test]
fn uncovering_the_focused_window_acknowledges_its_done() {
    let mut app = plain_app();
    let window_id = focused_window(&mut app, &["front", "back"]);
    app.handle_window_occlusion(window_id, true);
    app.after_dispatch();
    let front = pane_of(&app, window_id, 0);
    report(&mut app, front, b"\x1b]7501;state=done\x07");
    assert_eq!(markers(&mut app, window_id)[0], Some(sonicterm_ui::tabs::StatusMarker::Done));
    app.handle_window_occlusion(window_id, false);
    app.after_dispatch();
    assert_eq!(markers(&mut app, window_id)[0], None, "seen once uncovered");
}

/// Rules 1 and 3: a bell rung where the user saw it is not marked later when the window blurs
/// and the pane prints ordinary text.
#[test]
fn text_after_a_blur_makes_no_bell_mark() {
    let mut app = plain_app();
    let window_id = focused_window(&mut app, &["front", "back"]);
    let front = pane_of(&app, window_id, 0);
    output(&mut app, window_id, front, b"\x07");
    app.handle_window_focus_changed(window_id, false);
    app.after_dispatch();
    output(&mut app, window_id, front, b"text");
    assert!(!app.registry.windows[&window_id].tabs.tabs()[0].marks.bell, "no new bell");
}

/// Rule 3: a bell rung while its source is not listed is never made, so listing the source
/// again and printing text marks nothing.
#[test]
fn a_bell_rung_while_its_source_was_off_never_marks() {
    let mut app = plain_app();
    let window_id = focused_window(&mut app, &["front", "back"]);
    let back = pane_of(&app, window_id, 1);
    let quiet = sonicterm_cfg::status_line::AlertsSettings { bell: false, ..Default::default() };
    app.registry.windows.get_mut(&window_id).unwrap().alert_settings = Some(quiet);
    output(&mut app, window_id, back, b"\x07");
    app.registry.windows.get_mut(&window_id).unwrap().alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings::default());
    output(&mut app, window_id, back, b"text");
    assert!(!app.registry.windows[&window_id].tabs.tabs()[1].marks.bell, "never made");
}

/// Rule 1 and A14: selecting a tab in a window that does not hold focus is no visit, so its
/// queued 30 s command end still marks it as finished.
#[test]
fn selecting_a_tab_in_an_unfocused_window_keeps_its_command_end() {
    use sonicterm_vt::vt::CommandEvent;
    let mut app = plain_app();
    let other = child(&mut app, &["x", "build"]);
    app.registry.windows.get_mut(&other).unwrap().alert_settings =
        Some(sonicterm_cfg::status_line::AlertsSettings::default());
    let _focused = focused_window(&mut app, &["front"]);
    let pane = pane_of(&app, other, 1);
    app.registry.windows[&other].panes[&pane].command_events.lock().push(
        crate::app::PaneCommandEvent {
            event: CommandEvent::CmdEnd(Some(0)),
            at: Instant::now(),
            duration: Some(Duration::from_secs(30)),
        },
    );
    app.registry.windows.get_mut(&other).unwrap().tabs.activate(1);
    app.after_dispatch();
    app.command_maintenance(other, Instant::now());
    assert_eq!(app.registry.windows[&other].tabs.tabs()[1].marks.finished_secs, Some(30));
}

/// Rules 1 and 7: a torn-out tab keeps its drawn marks in its new window's bar until that
/// window is shown.
#[test]
fn a_torn_out_tab_keeps_its_marks_until_shown() {
    let mut tab = sonicterm_ui::tabs::Tab::new("moved");
    tab.marks.bell = true;
    let bar = crate::app::tear_out::torn_out_tab_bar(tab);
    assert!(bar.tabs()[0].marks.bell, "not seen before it is visible");
}

/// Rule 17: a reader that connects to a spare while health is in error, promoted and flushed,
/// takes that error as what it was told, so clearing it says "Health recovered".
#[test]
fn a_promoted_spare_hears_health_recover() {
    let mut config = sonicterm_cfg::config::Config::default();
    config.status_line.enabled = true;
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        config,
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let window_id = app.__test_seed_child_window(&["first", "second"]);
    let start = Instant::now();
    let _ = app.sync_status_line(start);
    app.set_config_reload_error(Some(&anyhow::anyhow!("bad key")));
    let spare = app.registry.remove_window(window_id).expect("the seeded window");
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.registry.insert_window(window_id, spare);
    let _ = app.flush_accessibility(start);
    app.set_config_reload_error(None);
    let heard = heard_for_a_minute(&mut app, &[window_id], start);
    assert_eq!(words(&heard, 0), ["Health recovered"], "{heard:?}");
}

/// Rules 12 and 18: a cross-window jump whose tab closes right after the press is dropped, so
/// with nothing else waiting no wake is reported.
#[test]
fn closing_the_jump_tab_reports_no_wake() {
    let (mut app, _first, second, pressed) = jumped_to_second();
    assert!(app.close_tab_at_in_child(second, 1));
    app.after_dispatch();
    assert_eq!(app.flush_accessibility(pressed + Duration::from_millis(100)), None);
}

/// Rules 13 and 18: a fallback said in a later window hears the tab's mark an earlier window
/// waited to say in the same flush, so that earlier window reports no wake for it.
#[test]
fn a_fallback_that_hears_another_windows_mark_leaves_no_wake() {
    let (mut app, first, second, start) = two_windows(&["front", "x", "agent", "bell"], &["y"]);
    app.after_dispatch();
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(3, |marks| marks.bell = true);
    let rung = start + Duration::from_secs(1);
    set_fake_now(rung);
    let _ = app.flush_accessibility(rung);
    let pane = pane_of(&app, first, 2);
    report(&mut app, pane, BLOCKED);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, second));
    let fallen = rung + Duration::from_secs(2);
    set_fake_now(fallen);
    let wake = app.flush_accessibility(fallen);
    assert_eq!(
        app.accessibility[&second].announced_text().as_deref(),
        Some("Could not bring the window forward: tab 3 needs you")
    );
    assert_eq!(wake, None, "nothing waits once the fallback heard the mark");
}

/// A9, A10 and rule 9a (amended): a jump pressed while no reader listens stays the pending jump,
/// and who says it is decided at delivery, so a reader that connects before then says it. The
/// flush that builds the first tree says nothing; after it the reader hears the jump first, then
/// the connect summary of the rest (rule 15).
#[test]
fn a_jump_pressed_without_a_reader_is_said_by_one_that_connects() {
    let mut app = plain_app();
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let start = Instant::now();
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    let window_id = focused_window(&mut app, &["front", "agent", "bell"]);
    let _ = app.sync_status_line(start);
    let pane = pane_of(&app, window_id, 1);
    report(&mut app, pane, BLOCKED);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(2, |marks| marks.bell = true);
    let _ = app.flush_accessibility(start);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, window_id));
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.after_dispatch();
    let first_tree = delivered(&app, window_id);
    let _ = app.flush_accessibility(start);
    assert_eq!(delivered(&app, window_id), first_tree, "nothing is said in the first tree");
    let heard = heard_for_a_minute(&mut app, &[window_id], start);
    assert_eq!(
        words(&heard, 0),
        ["Alerts tab 2: needs you", "Alerts: tab 3: bell"],
        "the jump, then the summary of the rest: {heard:?}"
    );
}

/// Rule 9a, A10 and A11: a jump pressed while no reader listens, then a reader connects before
/// the next flush. That flush sends the first tree, which a reader takes in without a live
/// change, so nothing is said in it: the jump waits for the delivery after it and is heard then.
#[test]
fn a_jump_due_at_the_first_tree_is_said_after_it() {
    let mut app = plain_app();
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let start = Instant::now();
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    let window_id = focused_window(&mut app, &["front", "agent"]);
    let _ = app.sync_status_line(start);
    let pane = pane_of(&app, window_id, 1);
    report(&mut app, pane, BLOCKED);
    let _ = app.flush_accessibility(start);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, window_id));
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.after_dispatch();
    let before = delivered(&app, window_id);
    let _ = app.flush_accessibility(start);
    assert_eq!(delivered(&app, window_id), before, "nothing is said in the first tree");
    let heard = heard_for_a_minute(&mut app, &[window_id], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"], "{heard:?}");
}

/// Rule 11, rule 12 and A10: a cross-window jump confirmed by focus waits in the pressed window,
/// whose reader the alerts interval holds back. Closing the pressed window does not take the
/// jump's tab out of the window it named, so the jump stays, and a reader that connects to that
/// window before delivery says it.
#[test]
fn closing_the_pressed_window_leaves_a_confirmed_jump_to_the_target_reader() {
    let (mut app, first, second, start) = two_windows(&["front", "bell"], &["x", "agent"]);
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(1);
    let pane = pane_of(&app, second, 1);
    report(&mut app, pane, BLOCKED);
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(1, |marks| marks.bell = true);
    app.after_dispatch();
    let rung = start + Duration::from_secs(1);
    set_fake_now(rung);
    let _ = app.flush_accessibility(rung);
    assert_eq!(app.accessibility[&first].announced_text().as_deref(), Some("Alerts tab 2: bell"));
    set_fake_now(rung + Duration::from_millis(100));
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, first));
    app.handle_window_focus_changed(first, false);
    app.handle_window_focus_changed(second, true);
    app.after_dispatch();
    let held = delivered(&app, first);
    let _ = app.flush_accessibility(rung + Duration::from_millis(200));
    assert_eq!(delivered(&app, first), held, "the alerts interval holds the jump back");
    assert!(app.close_child_window(first));
    app.handle_accessibility_request(second, AccessibilityRequest::InitialTree);
    app.after_dispatch();
    let heard = heard_for_a_minute(&mut app, &[second], rung);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"], "{heard:?}");
}

/// A3 and A9: a reader that leaves and comes back in one batch drops only what waited in its
/// window, never the app-wide pending jump, which it then says.
#[test]
fn a_reader_that_reconnects_keeps_the_pending_jump() {
    let (mut app, first, second, start) = two_windows(&["front", "agent"], &["x"]);
    let pane = pane_of(&app, first, 1);
    report(&mut app, pane, BLOCKED);
    let _ = heard_for_a_minute(&mut app, &[first, second], start);
    let pressed = start + Duration::from_secs(60);
    set_fake_now(pressed);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    app.after_dispatch();
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, first));
    app.handle_accessibility_request(first, AccessibilityRequest::Deactivated);
    app.handle_accessibility_request(first, AccessibilityRequest::InitialTree);
    app.after_dispatch();
    let heard = heard_for_a_minute(&mut app, &[first, second], pressed);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"], "{heard:?}");
}

/// A10: a flush is the jump's delivery, so a jump that meets a flush with no reader to say it is
/// dropped unsaid, and a reader that connects afterwards hears only its connect summary.
#[test]
fn a_jump_flushed_without_a_reader_is_dropped() {
    let mut app = plain_app();
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let start = Instant::now();
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    let window_id = focused_window(&mut app, &["front", "agent"]);
    let _ = app.sync_status_line(start);
    let pane = pane_of(&app, window_id, 1);
    report(&mut app, pane, BLOCKED);
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, window_id));
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    app.after_dispatch();
    let _ = app.flush_accessibility(start);
    app.handle_accessibility_request(window_id, AccessibilityRequest::InitialTree);
    app.after_dispatch();
    let heard = heard_for_a_minute(&mut app, &[window_id], start);
    assert_eq!(words(&heard, 0), ["Alerts: tab 2: needs you"], "{heard:?}");
}

/// Rule 9a: a reader that connects in the same flush as another window speaks keeps its connect
/// summary out of the first tree, even when that flush reads its wake again.
#[test]
fn a_connect_summary_stays_out_of_the_first_tree_when_another_window_speaks() {
    let (mut app, first, second, start) = two_windows(&["front", "x", "bell"], &["y", "z"]);
    app.handle_accessibility_request(first, AccessibilityRequest::Deactivated);
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(2, |marks| marks.bell = true);
    app.registry.windows.get_mut(&second).unwrap().tabs.mark(1, |marks| marks.bell = true);
    let later = start + Duration::from_secs(10);
    set_fake_now(later);
    app.handle_accessibility_request(first, AccessibilityRequest::InitialTree);
    let before = delivered(&app, first);
    let _ = app.flush_accessibility(later);
    assert_eq!(delivered(&app, first), before, "not in the first tree");
}

/// A13 and rule 18: the 2 s fallback wake is reported only while the fallback will be said. A
/// jump pressed in a window without a reader into another window without one leaves nothing to
/// say, so no wake is reported.
#[test]
fn a_cross_window_jump_no_reader_will_say_reports_no_wake() {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.config.status_line.accessibility.announce = vec![
        sonicterm_cfg::status_line::StatusSegmentId::Health,
        sonicterm_cfg::status_line::StatusSegmentId::Alerts,
    ];
    let start = Instant::now();
    set_fake_now(start);
    app.__test_set_dispatch_clock(fake_now);
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let first = child(&mut app, &["front"]);
    let second = child(&mut app, &["agent", "x"]);
    app.handle_window_focus_changed(first, true);
    app.after_dispatch();
    let _ = app.sync_status_line(start);
    let pane = pane_of(&app, second, 0);
    report(&mut app, pane, BLOCKED);
    app.after_dispatch();
    assert_eq!(app.flush_accessibility(start), None, "nothing waits before the jump");
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, first));
    app.after_dispatch();
    assert_eq!(app.flush_accessibility(start + Duration::from_millis(100)), None);
}

/// Rule 2 and S1: a visible pane's worker parses a blocked report and then a done for the same
/// record before the App handles the first summary. The blocked summary is judged on its own, so
/// the tab newly needs the user and gets a needs-you mark; the later done is then judged on its
/// own and, seen as it arrives, marks nothing.
#[test]
fn a_blocked_report_queued_before_a_done_still_makes_its_needs_you_mark() {
    let mut app = plain_app();
    let window_id = focused_window(&mut app, &["agent"]);
    let pane_id = pane_of(&app, window_id, 0);
    let queued = queue_reports(&mut app, pane_id, &[BLOCKED, DONE]);
    app.note_program_status(pane_id, queued[0]);
    let newest = app.registry.windows[&window_id].tabs.newest_unheard_mark();
    assert_eq!(
        newest.map(|(_, _, kind)| kind),
        Some(sonicterm_ui::tabs::MarkKind::NeedsYou),
        "the blocked report makes a needs-you mark"
    );
    assert_eq!(markers(&mut app, window_id)[0], Some(sonicterm_ui::tabs::StatusMarker::Blocked));
    app.note_program_status(pane_id, queued[1]);
    assert_eq!(markers(&mut app, window_id)[0], None, "a done seen as it arrives marks nothing");
}

/// Parse each of `reports` in `pane_id` as its own worker batch and return the summaries the
/// worker queued, in order, none of them handed to the App yet.
fn queue_reports(
    app: &mut App,
    pane_id: u64,
    reports: &[&[u8]],
) -> Vec<sonicterm_vt::vt::StatusSummary> {
    reports
        .iter()
        .map(|bytes| {
            let pane = app.registry.pane_mut(pane_id).expect("live pane");
            let events = pane.parser.lock().advance(bytes);
            events
                .into_iter()
                .rev()
                .find_map(|event| match event {
                    sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
                    _ => None,
                })
                .expect("a summary")
        })
        .collect()
}

/// Rule 2 and S1: a visible pane's worker queues done, blocked and done summaries before the
/// App handles the first. Acknowledging the first done ends only what that summary carried, so
/// the queued blocked summary is still judged on its own and makes a needs-you mark, and the
/// final done, seen as it arrives, marks nothing.
#[test]
fn a_done_seen_before_queued_reports_leaves_their_needs_you_mark() {
    let mut app = plain_app();
    let window_id = focused_window(&mut app, &["agent"]);
    let pane_id = pane_of(&app, window_id, 0);
    let queued = queue_reports(&mut app, pane_id, &[DONE, BLOCKED, DONE]);
    app.note_program_status(pane_id, queued[0]);
    app.note_program_status(pane_id, queued[1]);
    let newest = app.registry.windows[&window_id].tabs.newest_unheard_mark();
    assert_eq!(
        newest.map(|(_, _, kind)| kind),
        Some(sonicterm_ui::tabs::MarkKind::NeedsYou),
        "the queued blocked report makes a needs-you mark"
    );
    assert_eq!(markers(&mut app, window_id)[0], Some(sonicterm_ui::tabs::StatusMarker::Blocked));
    app.note_program_status(pane_id, queued[2]);
    assert_eq!(markers(&mut app, window_id)[0], None, "a done seen as it arrives marks nothing");
}
