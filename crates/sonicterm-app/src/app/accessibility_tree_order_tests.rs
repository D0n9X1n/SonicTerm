//! The second review cycle's ordering findings, each as a named test: a connect summary on a warm
//! spare, the order of a bell and a health change made before one flush, a replaced health
//! change's place, the alert slot's place while a jump names its only mark, an echo that leaves
//! a ready announcement to be said in the same delivery, and a health change of text alone.

use super::super::accessibility_tests::*;
use super::accessibility_tree_late_binding_tests::*;
use super::*;
use std::time::Duration;

/// Announce both alerts and health, as the ordering cases need.
fn announce_alerts_and_health(app: &mut App, start: Instant) {
    app.config.status_line.accessibility.announce =
        vec![StatusSegmentId::Alerts, StatusSegmentId::Health];
    let _ = app.sync_status_line(start);
}

/// What window `window_id`'s announcement node says now.
fn said(app: &App, window_id: WindowId) -> Option<String> {
    announced(app, window_id).map(|announcement| announcement.text)
}

/// Rule 9a: a reader connects to a warm spare and the post-event settle runs before the spare is
/// promoted. The settle must not end the summary of a window whose tab bar is not there yet, so
/// a request torn in afterwards folds into the summary instead of being said in the first tree.
#[test]
fn a_settle_before_a_spare_is_promoted_keeps_its_connect_summary() {
    let (mut app, first, second, start) =
        windows(&["front", "agent"], &["one", "two"], (true, true));
    app.handle_accessibility_request(second, AccessibilityRequest::Deactivated);
    let spare = app.registry.remove_window(second).expect("window B");
    app.handle_accessibility_request(second, AccessibilityRequest::InitialTree);
    app.after_dispatch();
    app.registry.insert_window(second, spare);
    block(&mut app, first, 1);
    app.transfer_tab(Some(first), 1, Some(second), 2).expect("the tab moves");
    app.after_dispatch();
    app.registry.windows.get_mut(&second).unwrap().tabs.activate(0);
    let heard = heard_for_a_minute(&mut app, &[second], start);
    assert_eq!(words(&heard, 0), ["Alerts: tab 3: needs you"]);
}

/// Rules 15 and 16: a bell, then a polite health warning, each dispatched, both before one flush.
/// The bell began to wait first, so it is said first.
#[test]
fn a_bell_made_before_a_health_warning_in_one_flush_is_said_first() {
    let (mut app, first, _, start) = windows(&["one", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    ring(&mut app, first, 1);
    app.after_dispatch();
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    app.after_dispatch();
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(said(&app, first).as_deref(), Some("Alerts tab 2: bell"));
}

/// A17: a recovery waits, a bell then waits, and a warning replaces the recovery. The warning
/// keeps the recovery's waiting place, so it is said before the newer bell.
#[test]
fn a_replaced_health_change_keeps_its_place_ahead_of_a_newer_bell() {
    let (mut app, first, _, start) = windows(&["front", "one", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    app.set_config_reload_error(Some(&anyhow::anyhow!("bad key")));
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.set_config_reload_error(None);
    let _ = app.flush_accessibility(start + Duration::from_secs(3));
    ring(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(4));
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    let _ = app.flush_accessibility(start + Duration::from_secs(5));
    let _ = app.flush_accessibility(start + Duration::from_secs(7));
    let text = said(&app, first).unwrap_or_default();
    assert!(!text.starts_with("Alerts") && !text.contains("recovered"), "{text:?}");
}

/// Rule 16 and A19: a jump names the alert slot's only waiting mark. The slot keeps its start
/// while that mark is unheard, so after a warning and a newer bell queue and the jump's tab
/// leaves, the alert that waited all along is said before the warning.
#[test]
fn a_jump_naming_the_only_waiting_mark_keeps_the_alert_slots_place() {
    let (mut app, first, second, start) =
        windows(&["front", "one", "agent", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    assert_eq!(said(&app, first).as_deref(), Some("Alerts tab 2: bell"));
    block(&mut app, first, 2);
    let _ = app.flush_accessibility(start + Duration::from_secs(3));
    jump(&mut app, first);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    let _ = app.flush_accessibility(start + Duration::from_secs(4));
    app.status_line.render_override = None;
    let _ = app.flush_accessibility(start + Duration::from_secs(5));
    ring(&mut app, first, 3);
    let _ = app.flush_accessibility(start + Duration::from_millis(5_500));
    move_tab(&mut app, first, 2, second, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(7));
    assert_eq!(said(&app, first).as_deref(), Some("Alerts tab 3: bell"));
}

/// Rule 15 and A4: an echo and a ready polite warning in one flush. The echo is heard unsaid and
/// the warning is said in that same delivery.
#[test]
fn an_echo_leaves_a_ready_warning_to_be_said_in_the_same_delivery() {
    let (mut app, first, _, start) = windows(&["front", "one"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(said(&app, first).as_deref(), Some("Alerts tab 2: bell"));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    let delivered = access(&app, first).delivered_count();
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    let interval = app.status_accessibility().announce_min_interval_ms;
    let _ = app.flush_accessibility(start + Duration::from_millis(1_000 + interval));
    assert_eq!(access(&app, first).delivered_count(), delivered + 1, "{:?}", said(&app, first));
    let text = said(&app, first).unwrap_or_default();
    assert!(!text.starts_with("Alerts"), "{text:?}");
}

/// Rule 16: an echo heard unsaid at the alert slot's turn does not restart the slot's wait while
/// an older unheard mark still waits, so that mark is said before a health change queued after
/// the slot began to wait.
#[test]
fn an_echo_at_the_alert_turn_keeps_the_slots_place_for_an_older_mark() {
    let (mut app, first, _, start) = windows(&["front", "one", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_millis(1_500));
    assert_eq!(said(&app, first).as_deref(), Some("Alerts tab 2: bell"));
    let window = app.registry.windows.get_mut(&first).unwrap();
    window.tabs.mark(2, |marks| marks.finished_secs = Some(30));
    let _ = app.flush_accessibility(start + Duration::from_secs(2));
    app.set_config_reload_error(Some(&anyhow::anyhow!("bad key")));
    let _ = app.flush_accessibility(start + Duration::from_millis(2_500));
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(1);
    app.registry.windows.get_mut(&first).unwrap().tabs.activate(0);
    ring(&mut app, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(3));
    app.set_config_reload_error(None);
    let _ = app.flush_accessibility(start + Duration::from_secs(4));
    let _ = app.flush_accessibility(start + Duration::from_millis(6_500));
    let _ = app.flush_accessibility(start + Duration::from_secs(12));
    assert_eq!(said(&app, first).as_deref(), Some("Alerts tab 3: finished after 30s"));
}

/// Rule 15: a polite health warning made at one event, then a mark made at a later event, both
/// before one flush. The warning began to wait first, so it is said first.
#[test]
fn a_health_warning_made_before_a_mark_in_one_flush_is_said_first() {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now};
    let (mut app, first, _, start) = windows(&["one", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    app.__test_set_dispatch_clock(fake_now);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    set_fake_now(start + Duration::from_secs(2));
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    app.after_dispatch();
    set_fake_now(start + Duration::from_secs(3));
    block(&mut app, first, 1);
    app.after_dispatch();
    let _ = app.flush_accessibility(start + Duration::from_secs(4));
    assert_eq!(said(&app, first).as_deref(), Some("Warning: Health Render software (forced)"));
}

/// Rules 7, 15 and 16: a finish in a window without a reader, then a polite health warning,
/// then the finished tab moves into the reader's window, all before one flush. The alert there
/// began to wait when the tab arrived, after the warning, so the warning is said first.
#[test]
fn a_mark_brought_in_after_a_health_warning_waits_behind_it() {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now};
    let (mut app, first, second, start) = windows(&["one", "two"], &["x", "done"], (true, false));
    announce_alerts_and_health(&mut app, start);
    app.__test_set_dispatch_clock(fake_now);
    set_fake_now(start + Duration::from_secs(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    let window = app.registry.windows.get_mut(&second).unwrap();
    window.tabs.mark(1, |marks| marks.finished_secs = Some(205));
    app.after_dispatch();
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    app.after_dispatch();
    move_tab(&mut app, second, 1, first, 1);
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    assert_eq!(said(&app, first).as_deref(), Some("Warning: Health Render software (forced)"));
}

/// Rule 17: health says a change of severity or text. A reader hears one reload error, then the
/// error changes to another text at the same severity, and after the interval it hears the new
/// text.
#[test]
fn a_health_change_of_text_at_the_same_severity_is_said() {
    let (mut app, first, _, start) = windows(&["one", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    app.set_config_reload_error(Some(&anyhow::anyhow!("at line 3")));
    app.after_dispatch();
    let told = start + Duration::from_secs(1);
    let _ = app.flush_accessibility(told);
    assert_eq!(said(&app, first).as_deref(), Some("Error: Health Config line 3"));
    app.set_config_reload_error(None);
    app.set_theme_reload_error(Some(&anyhow::anyhow!("at line 7")));
    app.after_dispatch();
    let heard = heard_for_a_minute(&mut app, &[first], told);
    assert_eq!(words(&heard, 0), ["Error: Health Theme line 7"], "{heard:?}");
}

/// Rules 15 and 16, A19: a bell, then that tab closes, then a polite health warning, then a bell
/// on another tab, each dispatched, all before one flush. The alert waits only while an unheard
/// mark it would say exists, so the close ends the first bell's wait and the second bell starts
/// a fresh one, after the warning: the older warning is said first.
#[test]
fn a_bell_after_its_tab_closed_waits_behind_an_older_warning() {
    use crate::app::redraw::redraw_dispatch_tests::{fake_now, set_fake_now};
    let (mut app, first, _, start) = windows(&["front", "one", "two"], &["x"], (true, false));
    announce_alerts_and_health(&mut app, start);
    app.__test_set_dispatch_clock(fake_now);
    set_fake_now(start + Duration::from_secs(1));
    let _ = app.flush_accessibility(start + Duration::from_secs(1));
    set_fake_now(start + Duration::from_secs(2));
    ring(&mut app, first, 1);
    app.after_dispatch();
    set_fake_now(start + Duration::from_secs(3));
    assert!(app.close_tab_at_in_child(first, 1));
    app.after_dispatch();
    set_fake_now(start + Duration::from_secs(4));
    app.status_line.render_override = Some(sonicterm_ui::status_line::RenderHealth::SoftwareForced);
    app.after_dispatch();
    set_fake_now(start + Duration::from_secs(5));
    ring(&mut app, first, 1);
    app.after_dispatch();
    let _ = app.flush_accessibility(start + Duration::from_secs(6));
    assert_eq!(said(&app, first).as_deref(), Some("Warning: Health Render software (forced)"));
}
