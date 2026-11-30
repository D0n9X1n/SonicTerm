//! The reviewed failure cases of a mark or jump that moves, closes, is suppressed or renumbers
//! before it is said, each as a named test: what a reader hears is derived from the tabs as they
//! are when it is said, never from words, numbers or serials stored when it was queued.

use super::super::accessibility_tests::*;
use super::*;
use sonicterm_cfg::keymap::Action;
use sonicterm_cfg::status_line::{AlertsSettings, StatusSegmentId};
use std::time::{Duration, Instant};

pub(super) const BLOCKED: &[u8] = b"\x1b]7501;state=blocked:kind=permission\x07";

/// Hand `pane_id` an OSC 7501 report as its VT worker and the event loop do.
pub(super) fn report(app: &mut App, pane_id: u64, bytes: &[u8]) {
    let summary = {
        let pane = app.registry.pane_mut(pane_id).unwrap();
        let events = pane.parser.lock().advance(bytes);
        events.into_iter().rev().find_map(|event| match event {
            sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
    };
    app.note_program_status(pane_id, summary.expect("a summary"));
}

/// The pane of tab `tab` in `window_id`.
pub(super) fn pane_of(app: &App, window_id: WindowId, tab: usize) -> u64 {
    app.registry.windows[&window_id].tab_states[tab].active_pane
}

/// Block tab `tab` of `window_id`.
pub(super) fn block(app: &mut App, window_id: WindowId, tab: usize) {
    let pane = pane_of(app, window_id, tab);
    report(app, pane, BLOCKED);
}

/// Ring the bell of tab `tab` of `window_id`.
pub(super) fn ring(app: &mut App, window_id: WindowId, tab: usize) {
    app.registry.windows.get_mut(&window_id).unwrap().tabs.mark(tab, |marks| marks.bell = true);
}

/// Window `titles` as a headless child, tab 1 active, laid out, with a window number.
pub(super) fn child(app: &mut App, titles: &[&str]) -> WindowId {
    let id = app.__test_seed_child_window(titles);
    app.registry.window_keys.intern(id);
    let window = app.registry.windows.get_mut(&id).unwrap();
    window.test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
    window.tabs.activate(0);
    id
}

/// An app with windows A and B of `titles`, A holding keyboard focus, and readers on `readers`.
pub(super) fn windows(
    a_titles: &[&str],
    b_titles: &[&str],
    readers: (bool, bool),
) -> (App, WindowId, WindowId, Instant) {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    app.i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let first = child(&mut app, a_titles);
    let second = child(&mut app, b_titles);
    app.handle_window_focus_changed(first, true);
    app.after_dispatch();
    let _ = app.sync_status_line(Instant::now());
    let start = Instant::now();
    if readers.0 {
        activate(&mut app, first, start);
    }
    if readers.1 {
        activate(&mut app, second, start);
    }
    (app, first, second, start)
}

/// Move tab `from` of `source` to position `to` of `target`, as a drag does.
pub(super) fn move_tab(app: &mut App, source: WindowId, from: usize, target: WindowId, to: usize) {
    app.transfer_tab(Some(source), from, Some(target), to).expect("the tab moves");
    app.after_dispatch();
    for window in [source, target] {
        if let Some(window) = app.registry.windows.get_mut(&window) {
            window.tabs.activate(0);
        }
    }
}

/// Jump from `window_id` to the next tab that needs the user.
pub(super) fn jump(app: &mut App, window_id: WindowId) {
    assert!(app.run_action_for_window(&Action::FocusNextNeedsYou, window_id));
}

/// Everything each reader of `windows` hears from `from` for a minute, flushing every second.
pub(super) fn heard_for_a_minute(
    app: &mut App,
    windows: &[WindowId],
    from: Instant,
) -> Vec<(usize, String)> {
    let mut heard = Vec::new();
    let mut counts: Vec<u64> = windows
        .iter()
        .map(|id| app.accessibility.get(id).map_or(0, |state| state.delivered_count()))
        .collect();
    for second in 1..=60 {
        let _ = app.flush_accessibility(from + Duration::from_secs(second));
        for (slot, id) in windows.iter().enumerate() {
            let now = app.accessibility.get(id).map_or(0, |state| state.delivered_count());
            if now != counts[slot] {
                // When: `delivered_count` moved, a new announcement was put on the node.
                heard.extend(announced(app, *id).map(|said| (slot, said.text)));
                counts[slot] = now;
            }
        }
    }
    heard
}

/// The words window `slot` heard.
pub(super) fn words(heard: &[(usize, String)], slot: usize) -> Vec<&str> {
    heard.iter().filter(|(at, _)| *at == slot).map(|(_, text)| text.as_str()).collect()
}

#[test]
fn suppressing_one_tabs_mark_never_hears_another_tab() {
    // A says tab 1's bell, queues a jump to newly blocked tab 2, then tab 1 rings again (the same
    // words, so it is not said). Tab 2 moves to B before the jump: B still says the request.
    let (mut app, first, second, start) = windows(&["front", "one", "agent"], &["x"], (true, true));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    block(&mut app, first, 2);
    jump(&mut app, first);
    // Visiting tab 1 clears its drawn bell, so the next ring is a new mark with the same words.
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    ring(&mut app, first, 1);
    // Flushed inside the alerts interval: the jump still waits, and the repeated bell is not said.
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    move_tab(&mut app, first, 2, second, 1);
    let heard = heard_for_a_minute(&mut app, &[first, second], start + Duration::from_secs(1));
    assert!(words(&heard, 1).contains(&"Alerts tab 2: needs you"), "{heard:?}");
}

#[test]
fn a_jump_hears_only_the_kind_it_said() {
    // Tab 2 blocks, then rings. The jump says it needs the user; its bell is still news.
    let (mut app, first, _, start) = windows(&["front", "agent"], &["x"], (true, false));
    block(&mut app, first, 1);
    ring(&mut app, first, 1);
    jump(&mut app, first);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    let said = words(&heard, 0);
    assert!(said.contains(&"Alerts tab 2: needs you"), "{said:?}");
    assert!(said.contains(&"Alerts tab 2: bell"), "the bell is not lost: {said:?}");
}

#[test]
fn a_jump_to_a_tab_without_a_passive_mark_is_dropped_when_the_tab_leaves() {
    // needs_you is left out of the sources, so blocking marks nothing passive. The jump to it is
    // queued; the tab moves to B before it is said, so A does not say a tab it no longer holds.
    let (mut app, first, second, start) = windows(&["front", "agent"], &["x"], (true, false));
    app.__test_list_needs_you(false);
    block(&mut app, first, 1);
    jump(&mut app, first);
    move_tab(&mut app, first, 1, second, 1);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert!(words(&heard, 0).is_empty(), "{heard:?}");
}

#[test]
fn a_waiting_jump_says_the_tabs_number_when_it_is_said() {
    // A jump to blocked tab 3 waits; tab 1 closes first, so the tab is number 2 when it is said.
    let (mut app, first, _, start) = windows(&["one", "two", "agent"], &["x"], (true, false));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start);
    block(&mut app, first, 2);
    jump(&mut app, first);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    assert!(app.close_tab_at_in_child(first, 0));
    let heard = heard_for_a_minute(&mut app, &[first], start);
    let said = words(&heard, 0);
    assert!(said.contains(&"Alerts tab 2: needs you"), "{said:?}");
    assert!(!said.contains(&"Alerts tab 3: needs you"), "{said:?}");
}

#[test]
fn a_tab_that_left_and_came_back_cancels_its_waiting_jump() {
    // An already heard request; a jump to it is queued, and the tab goes A -> B -> A before the
    // next flush. The jump named where it was; it is not said.
    let (mut app, first, second, start) = windows(&["front", "agent"], &["x"], (true, false));
    block(&mut app, first, 1);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"]);
    jump(&mut app, first);
    move_tab(&mut app, first, 1, second, 1);
    move_tab(&mut app, second, 1, first, 1);
    let later = start + Duration::from_secs(60);
    let heard = heard_for_a_minute(&mut app, &[first], later);
    assert!(words(&heard, 0).is_empty(), "{heard:?}");
}

#[test]
fn delivering_a_jump_wakes_for_the_next_unheard_mark() {
    // Tabs 3 then 2 block; the jump to 2 is said, and tab 3's request, now the newest unheard
    // mark, gets a wake of its own.
    let (mut app, first, _, start) = windows(&["front", "two", "three"], &["x"], (true, false));
    block(&mut app, first, 2);
    block(&mut app, first, 1);
    jump(&mut app, first);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let mut wake = app.flush_accessibility(start + Duration::from_secs(30));
    let mut said = vec![announced(&app, first).map(|said| said.text)];
    while let Some(at) = wake.take() {
        wake = app.flush_accessibility(at);
        said.push(announced(&app, first).map(|said| said.text));
    }
    assert!(said.contains(&Some("Alerts tab 3: needs you".to_owned())), "{said:?}");
}

#[test]
fn a_suppressed_waiting_request_is_not_replayed() {
    // A's request waits; a newer bell arrives, needs_you is left out and flushed, then listed
    // again and the blocked tab moves to B: nothing new happened, so B says nothing.
    let (mut app, first, second, start) = windows(&["front", "one", "agent"], &["x"], (true, true));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    block(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.registry.windows.get_mut(&first).unwrap().tabs.mark(1, |marks| marks.notify = true);
    app.__test_list_needs_you(false);
    let _ = app.flush_accessibility(start + Duration::from_secs(3));
    app.__test_list_needs_you(true);
    move_tab(&mut app, first, 2, second, 1);
    let heard = heard_for_a_minute(&mut app, &[first, second], start + Duration::from_secs(3));
    assert!(words(&heard, 1).is_empty(), "{heard:?}");
}

#[test]
fn removing_a_source_silences_its_waiting_alert() {
    let (mut app, first, _, start) = windows(&["one", "two", "three"], &["x"], (true, false));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    ring(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.__test_set_alert_sources(AlertsSettings { bell: false, ..AlertsSettings::default() });
    let heard = heard_for_a_minute(&mut app, &[first], start + Duration::from_secs(2));
    assert!(words(&heard, 0).is_empty(), "{heard:?}");
}

#[test]
fn renumbering_a_waiting_alert_to_the_last_words_is_not_said_again() {
    // "tab 2: bell" was said; tab 3 rings while the interval runs, then tab 1 closes, so the waiting
    // bell is now "tab 2: bell" too. The words are worded when said, and words just said are not
    // said again.
    let (mut app, first, _, start) = windows(&["one", "two", "three"], &["x"], (true, false));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    ring(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    assert!(app.close_tab_at_in_child(first, 0));
    let heard = heard_for_a_minute(&mut app, &[first], start + Duration::from_secs(2));
    assert!(words(&heard, 0).is_empty(), "{heard:?}");
}

#[test]
fn a_waiting_bell_is_said_before_a_newer_health_warning() {
    // The second bell waits its interval; a polite health warning arrives just as it is due.
    let (mut app, first, _, start) = windows(&["one", "two", "three"], &["x"], (true, false));
    app.config.status_line.accessibility.announce =
        vec![StatusSegmentId::Alerts, StatusSegmentId::Health];
    let _ = app.sync_status_line(start);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    ring(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    let interval = app.status_accessibility().announce_min_interval_ms;
    let due = start + Duration::from_secs(1) + Duration::from_millis(interval);
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    let _ = app.flush_accessibility(due);
    assert_eq!(announced(&app, first).map(|said| said.text).as_deref(), Some("Alerts tab 3: bell"));
}

#[test]
fn hearing_through_a_middle_mark_hears_exactly_the_older_ones() {
    // Marks on tabs 2, 3 and 4 in that order; hearing through tab 3's leaves tab 4's unheard,
    // which goes with tab 4: the source then has nothing unheard, and the destination does.
    let mut bar = sonicterm_ui::tabs::TabBar::new();
    for title in ["a", "b", "c", "d"] {
        bar.push(sonicterm_ui::tabs::Tab::new(title));
    }
    bar.activate(0);
    bar.mark(1, |marks| marks.bell = true);
    bar.mark(2, |marks| marks.notify = true);
    let (middle, _) = bar.last_mark();
    bar.mark(3, |marks| marks.finished_secs = Some(2));
    bar.hear_marks_through(middle);
    let newest = bar.tabs()[3].id;
    let unheard = bar.newest_unheard_mark().map(|(_, id, _)| id);
    assert_eq!(unheard, Some(newest), "the newer mark is not heard by a middle serial");
    let moved = bar.detach(newest).expect("the newest tab");
    assert_eq!(bar.newest_unheard_mark(), None, "only heard marks remain");
    let mut other = sonicterm_ui::tabs::TabBar::new();
    other.push(sonicterm_ui::tabs::Tab::new("x"));
    other.activate(0);
    other.insert(1, moved);
    other.activate(0);
    assert_eq!(other.newest_unheard_mark().map(|(_, id, _)| id), Some(newest), "it moved unheard");
}

#[test]
fn a_deferred_tear_out_of_a_childs_last_marked_tab_is_said_once_where_it_lands() {
    // B's only tab blocks; a deferred tear-out takes it into A through the installer seam and
    // reaps B. A says the request once, under its number in A, and an older bell A has not said
    // yet is not silenced by the tab leaving B.
    let (mut app, first, second, start) = windows(&["front", "one"], &["agent"], (true, true));
    ring(&mut app, first, 1);
    block(&mut app, second, 0);
    let tab_id = app.tab_id_at(second, 0).expect("B's tab");
    app.drain_pending_tear_out_with_installer(
        crate::app::PendingTearOut {
            source_window: second,
            source_tab_idx: 0,
            source_tab_id: Some(tab_id),
            drop_screen_pos: None,
        },
        |app, transaction, _, _| transaction.attach(app, first, 2).ok().map(|()| first),
    );
    app.after_dispatch();
    assert!(!app.registry.windows.contains_key(&second), "B is reaped");
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 3: needs you"], "said once, under its number in A");
    let source_tab = app.registry.windows[&first].tabs.tabs()[2].id;
    assert_eq!(
        app.registry.windows[&first].tabs.newest_unheard_mark().map(|(_, id, _)| id),
        None,
        "the request was heard: {source_tab:?}"
    );
}

#[test]
fn a_new_request_after_closing_the_newest_marks_tab_is_said() {
    let (mut app, first, _, start) = windows(&["one", "two", "three"], &["x"], (true, false));
    ring(&mut app, first, 2);
    assert!(app.close_tab_at_in_child(first, 2));
    block(&mut app, first, 1);
    let heard = heard_for_a_minute(&mut app, &[first], start);
    assert_eq!(words(&heard, 0), ["Alerts tab 2: needs you"]);
}
