//! Interleave a real output acknowledgement, a query extension and a native redraw callback.

use super::*;
use crate::app::{
    display_link::PacingMode,
    output_event::OutputEvent,
    redraw::{
        redraw_dispatch_tests::{at_ms, fake_now, set_fake_now, test_base},
        RedrawCause,
    },
};
use winit::event::Ime;

// The flush installs the new revision of the old query. The IME edit arrives before its draw.
// Only vary whether the native callback beats the worker's replacement publication.
fn revision_edit(early: bool, software: bool, mode: PacingMode) {
    let (mut app, owner, pane_id, handles, mut worker) = live_search(1024);
    set_fake_now(test_base());
    app.__test_set_dispatch_clock(fake_now);
    app.set_software_render_degrade(software);
    assert!(app.search_handle_ime_commit(owner, "hi"));
    let prime = drive_search_publications(&mut app, owner, &handles, &mut worker, false);
    assert_eq!(prime.len(), 1);
    let base = fake_now();
    set_fake_now(at_ms(base, 1));
    process_pane_vt_batch_and_publish(
        &handles,
        b"\r\nbatch-a\r\nbatch-b\r\nbatch-c\r\nbatch-d\r\nhit\r\n",
        None,
        &mut None,
        &mut SyncLatch::default(),
        None,
        |_| {},
    );
    let mut event = None;
    worker.flush(&handles, || {
        handles.send_output_with(|window_id| {
            event = Some(OutputEvent::Pane { window_id, pane_id });
            true
        })
    });
    app.service_output_event(event.unwrap(), fake_now());
    let revision = handles.parser.lock().grid().revision();
    let window = app.registry.windows.get_mut(&owner).unwrap();
    assert_ne!(window.tab_states[0].search.as_ref().unwrap().last_revision, revision);
    assert_eq!(window.panes[&pane_id].display_view().unwrap().payload.grid.revision(), revision);
    window.redraw.monitor_period = Duration::from_millis(10);
    window.redraw.store_pacing(mode);
    app.mark_window_redraw(owner, RedrawCause::Input);
    app.handle_window_ime(owner, Ime::Commit("t".into()));
    let mut presented = Vec::new();
    if early {
        // No display lease exists yet. A callback cannot present or spend the edit's bypass.
        assert!(app.registry.pane(pane_id).unwrap().display_view().is_none());
        let held = handles.parser.lock();
        if app.admit_installed_redraw(owner) {
            let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 480.0);
            assert!(app.capture_display_frame(owner, outer).unwrap().is_none());
            app.registry.windows.get_mut(&owner).unwrap().discard_sync_resets();
        }
        drop(held);
    }
    let mut notifications = 0;
    worker.service(&handles, || notifications += 1);
    assert_eq!(notifications, 1);
    assert!(worker.search.is_none(), "the extension fits in the first worker turn");
    app.history_search_ready(pane_id);
    assert!(app.registry.windows[&owner].visible_output_advanced());
    set_fake_now(at_ms(base, 2));
    if software || !cfg!(target_os = "macos") {
        assert!(!app.admit_installed_redraw(owner), "ordinary pacing must remain in force");
        set_fake_now(at_ms(base, 50));
    }
    record_search_present_now(&mut app, owner, &handles, &mut presented);
    let parser = handles.parser.lock();
    assert_eq!(presented.len(), 1);
    assert_eq!(presented[0].query, "hit");
    assert!(!presented[0].history_pending());
    assert_eq!(presented[0].last_revision, revision);
    assert_eq!(presented[0].matches, find_in_grid(parser.grid(), "hit", false));
    assert_eq!(presented[0].work().full_scans, prime[0].work().full_scans);
    assert_eq!(app.registry.pane(pane_id).unwrap().observed_output_generation, 1);
    drop(parser);
    assert!(!app.admit_installed_redraw(owner), "the installed edit spends its one attempt");
    worker.finish();
}

/// With no racing redraw the combined edit should use only one complete worker publication.
#[test]
fn history_search_revision_edit_worker_first_control() {
    if !crate::app::pty_test_support::isolated() {
        revision_edit(false, false, PacingMode::Timer);
    }
}

/// Neither a timer nor a display-link wake should be needed for a ready Mac hardware edit
/// just because the output callback arrived before its replacement. Software stays capped.
#[test]
fn history_search_revision_edit_callback_before_worker() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    revision_edit(true, true, PacingMode::Timer);
    for mode in [PacingMode::Timer, PacingMode::Link] {
        revision_edit(true, false, mode);
    }
}
