//! Local search edits do not write to the PTY. Exercise their admission independently of echo.

use super::*;
use crate::app::display_link::PacingMode;
use crate::app::redraw::redraw_dispatch_tests::{at_ms, paced_owners, publish_output, test_base};
use sonicterm_ui::search::SearchState;
use winit::event::Ime;

/// Seed both owners with an existing field and settle the initial output before the timed case.
fn search_owners(counted: bool, base: Instant) -> (App, WindowId, WindowId) {
    let (mut app, main, child) =
        if counted { paced_owners(base) } else { super::super::redraw_tests::owners() };
    for owner in [main, child] {
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.redraw.monitor_period = Duration::from_millis(10);
        window.tab_states[0].search = Some(SearchState::new());
        let snapshot = app.snapshot_window_redraw_at(owner, base).unwrap();
        app.finish_window_redraw(owner, &snapshot, FrameSettlement::Presented, base);
    }
    (app, main, child)
}

/// Mirror the source event's input mark, then use production IME routing and matcher application.
fn edit(app: &mut App, owner: WindowId, text: &str) {
    app.mark_window_redraw(owner, RedrawCause::Input);
    app.handle_window_ime(owner, Ime::Commit(text.to_owned()));
}

/// Vary only visible output for each host, counter mode, owner and pacing source. A local edit
/// must not wait an extra tick on Mac hardware, but its sibling's PTY echo remains paced.
#[test]
fn local_search_commit_with_concurrent_output_has_one_mac_hardware_attempt() {
    for counted in [false, true] {
        for child_owner in [false, true] {
            for mode in [PacingMode::Timer, PacingMode::Link] {
                for output in [false, true] {
                    let base = test_base();
                    let (mut app, main, child) = search_owners(counted, base);
                    let (owner, other) = if child_owner { (child, main) } else { (main, child) };
                    app.registry.windows.get_mut(&owner).unwrap().redraw.store_pacing(mode);
                    if output {
                        publish_output(&app, owner);
                    }
                    publish_output(&app, other);
                    app.mark_window_redraw(other, RedrawCause::Input);
                    edit(&mut app, owner, "needle");
                    assert_eq!(app.__test_search_query_cursor(Some(owner)), Some(("needle", 6)));
                    let now = at_ms(base, 1);
                    assert!(!app.begin_window_redraw(other, now));
                    let admitted = app.begin_window_redraw(owner, now);
                    assert_eq!(
                        admitted,
                        !output || cfg!(target_os = "macos"),
                        "counted={counted} child={child_owner} mode={mode:?} output={output}"
                    );
                    if admitted {
                        let snapshot = app.snapshot_window_redraw_at(owner, now).unwrap();
                        app.finish_window_redraw(owner, &snapshot, FrameSettlement::Failed, now);
                        publish_output(&app, owner);
                        assert!(!app.begin_window_redraw(owner, at_ms(base, 2)));
                    }
                }
            }
        }
    }
}

/// Unchanged input, a replaced field, a tab round trip or a newer ordinary input must not
/// borrow the edit's priority. The software path must remain paced even for a genuine edit.
#[test]
fn stale_search_edits_and_software_do_not_bypass_output_pacing() {
    for case in ["control", "input", "reopen", "close", "switch", "topology", "software", "pane"] {
        let base = test_base();
        let (mut app, _, owner) = search_owners(true, base);
        app.set_software_render_degrade(case == "software");
        publish_output(&app, owner);
        edit(&mut app, owner, if case == "control" { "\n" } else { "a" });
        match case {
            "input" => app.mark_window_redraw(owner, RedrawCause::Input),
            "reopen" => assert!(app.open_search_in_child(owner)),
            "close" => {
                use winit::keyboard::{Key, ModifiersState, NamedKey};
                assert!(app.search_handle_key_parts(
                    owner,
                    &Key::Named(NamedKey::Escape),
                    ModifiersState::empty(),
                    None,
                    None,
                ));
            }
            "pane" => {
                // Change only the focus identity; isolate the owner check from a topology mark.
                let window = app.registry.windows.get_mut(&owner).unwrap();
                window.tab_states[0].active_pane = window.tab_states[1].active_pane;
            }
            "switch" => {
                let window = app.registry.windows.get_mut(&owner).unwrap();
                window.tabs.activate(1);
                window.tabs.activate(0);
            }
            "topology" => app.mark_window_redraw(owner, RedrawCause::Topology),
            _ => {}
        }
        assert!(!app.begin_window_redraw(owner, at_ms(base, 1)), "{case}");
    }
}

/// Priority is spent at admission, not settlement. An already accepted display-link tick is
/// discarded rather than reported as the reason a local query could draw immediately.
#[cfg(target_os = "macos")]
#[test]
fn search_admission_spends_priority_without_crediting_a_link_tick() {
    let base = test_base();
    let (mut app, owner, _) = search_owners(true, base);
    publish_output(&app, owner);
    edit(&mut app, owner, "first");
    let state = &mut app.registry.windows.get_mut(&owner).unwrap().redraw;
    state.store_pacing(PacingMode::Link);
    state.link_live = Some(7);
    state.link_permit = Some(7);
    assert!(app.begin_window_redraw(owner, at_ms(base, 1)));
    let state = &app.registry.windows[&owner].redraw;
    assert!(state.search_edit.is_none());
    assert!(state.link_permit.is_none());
    let counters = state.frame_counters.as_deref().unwrap();
    assert_eq!((counters.display_link_admissions, counters.display_link_fallbacks), (0, 0));
}

/// A pending local edit must survive a higher-priority hold without bypassing it. Clear only
/// the hold, leaving the output generation and both pacing clocks unchanged.
#[cfg(target_os = "macos")]
#[test]
fn local_search_waits_for_sync_contention_and_surface_timeout() {
    use crate::app::spawn_pane::{pack_sync_deadline, sync_word_of};
    use sonicterm_vt::vt::SyncState;
    for cause in ["sync", "contention", "timeout"] {
        let base = test_base();
        let (mut app, owner, _) = search_owners(true, base);
        publish_output(&app, owner);
        edit(&mut app, owner, "n");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let pane_id = window.tab_states[0].active_pane;
        match cause {
            "sync" => {
                let pane = &window.panes[&pane_id];
                let state = SyncState { set: true, epoch: 1, resets: 0 };
                pane.sync_deadline_word
                    .store(pack_sync_deadline(1, at_ms(base, 6)), Ordering::Relaxed);
                pane.sync_word.store(sync_word_of(state), Ordering::Release);
            }
            "contention" => window.retry_not_before = Some(at_ms(base, 6)),
            _ => window.redraw.timeout_pending = true,
        }
        assert!(!app.begin_window_redraw(owner, at_ms(base, 1)), "{cause}");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.panes[&pane_id].sync_word.store(0, Ordering::Release);
        window.retry_not_before = None;
        window.redraw.timeout_pending = false;
        assert!(app.begin_window_redraw(owner, at_ms(base, 2)), "{cause}");
    }
}
