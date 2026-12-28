//! The signs a bell gives, whatever the status line shows.

use super::output_event_tests::{owners, tab_pane, worker_batch};
use super::*;

/// The windows the system was asked to point out on this thread since the last call.
fn attention_asked() -> Vec<WindowId> {
    ATTENTION_REQUESTS.with(|requests| requests.take())
}

/// Ring in `pane_id` and service its output as the event loop would.
fn ring(app: &mut App, window_id: WindowId, pane_id: u64) {
    worker_batch(app, window_id, pane_id, b"\x07");
    app.service_output_event(OutputEvent::Pane { window_id, pane_id }, Instant::now());
}

/// With no status line and no screen reader a ring still draws the bell on its hidden tab, and it
/// stays an ordinary tab for the alerts segment, which nobody listed.
#[test]
fn a_ring_shows_on_its_tab_without_the_status_line() {
    let (mut app, _main, child) = owners();
    app.registry.set_frontmost(Some(child));
    assert_eq!(app.registry.windows[&child].alert_settings, None);
    let (active, hidden) = (tab_pane(&app, child, 0), tab_pane(&app, child, 1));
    ring(&mut app, child, active);
    ring(&mut app, child, hidden);
    let tabs = app.registry.windows[&child].tabs.tabs();
    assert!(!tabs[0].rang && tabs[1].rang);
    assert!(!tabs[1].marks.is_marked());
    app.registry.windows.get_mut(&child).unwrap().tabs.activate(1);
    app.acknowledge_tab_activations();
    assert!(!app.registry.windows[&child].tabs.tabs()[1].rang, "visited");
    assert_eq!(attention_asked(), [], "the focused window needs no attention");
}

/// A window without focus asks for attention once however often its panes ring, the active tab's
/// included; focusing it ends the request, and a ring after it loses focus asks again.
#[test]
fn an_unfocused_window_asks_for_attention_once_until_it_is_visited() {
    let (mut app, main, child) = owners();
    app.registry.set_frontmost(None);
    let (active, hidden) = (tab_pane(&app, child, 0), tab_pane(&app, child, 1));
    for pane_id in [active, hidden, active, active] {
        ring(&mut app, child, pane_id);
    }
    assert_eq!(attention_asked(), [child]);
    app.handle_window_focus_changed(child, true);
    assert!(!app.registry.windows[&child].attention_asked);
    ring(&mut app, child, active);
    assert_eq!(attention_asked(), [], "a focused window is being looked at");

    // Output after the focus moves on is not a new ring, although the last one was never
    // acknowledged by leaving the tab.
    app.handle_window_focus_changed(child, false);
    worker_batch(&app, child, active, b"text");
    app.service_output_event(
        OutputEvent::Pane { window_id: child, pane_id: active },
        Instant::now(),
    );
    assert_eq!(attention_asked(), []);
    ring(&mut app, child, active);
    assert_eq!(attention_asked(), [child]);

    // While another window of the app has focus, macOS ignores a request, so none is spent there.
    app.handle_window_focus_changed(child, true);
    app.handle_window_focus_changed(child, false);
    app.registry.set_frontmost(Some(main));
    ring(&mut app, child, active);
    let expected = if cfg!(target_os = "macos") { vec![] } else { vec![child] };
    assert_eq!(attention_asked(), expected);
    app.registry.set_frontmost(None);
    ring(&mut app, child, active);
    let expected = if cfg!(target_os = "macos") { vec![child] } else { vec![] };
    assert_eq!(attention_asked(), expected);
}
