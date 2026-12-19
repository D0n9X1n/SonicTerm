//! UI refits must reach the sole producer even when its PTY is silent.

use super::{PaneVtHandles, SnapshotWorker};
use crate::app::{
    child_window::resize_visible_panes_in_child_for_pointer, pane_publication::ViewKey,
    redraw::RedrawCause, App, Config, Keymap, PaneState, Theme,
};
use sonicterm_ui::pane::Rect;
use std::sync::{atomic::Ordering, Arc};

fn fixture() -> (App, u64) {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let id = app.__test_seed_tab("idle");
    app.main_mut().unwrap().test_pane_viewport =
        Some((Rect::new(0.0, 0.0, 540.0, 240.0), 10.0, 20.0));
    (app, id)
}

fn check_refit(pane: &PaneState, before: ViewKey, route: &str) -> ViewKey {
    let key = pane.display_key();
    let requested = pane.publication.requested_view().map(|weak| weak.upgrade().unwrap().key);
    let committed = pane.display_view().map(|view| view.key());
    let parser = pane.parser.lock();
    let cells = (parser.grid().cols, parser.grid().rows);
    eprintln!("{route}: before={before:?} after={key:?} cells={cells:?} demand={requested:?} committed={committed:?}");
    assert_eq!(cells, (54, 12));
    assert_eq!(key, ViewKey { layout_epoch: before.layout_epoch + 1, ..before });
    assert_eq!(pane.output_generation.load(Ordering::Acquire), 0);
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    key
}

/// The pointer topology path is the control: both writers resize the same idle seed, without
/// changing style or waiting for the next output event to commit the new dimensions.
#[test]
fn idle_refit_commits_the_new_layout_without_output() {
    for topology in [true, false] {
        let (mut app, id) = fixture();
        let pane = app.registry.pane(id).unwrap();
        let old = Arc::clone(pane.display_view().unwrap());
        let sequence = pane.change_signal.sequence();
        let output = app.main().unwrap().redraw.cause_generation(RedrawCause::Output);
        let route = if topology {
            resize_visible_panes_in_child_for_pointer(app.main_mut().unwrap());
            "topology control"
        } else {
            app.set_font_size(17.0);
            "live font"
        };
        let pane = app.registry.pane(id).unwrap();
        let key = check_refit(pane, old.key(), route);
        let current = pane.display_view().unwrap();
        assert_eq!(current.key(), key);
        assert!(current.serial > old.serial);
        assert_eq!((current.payload.grid.cols(), current.payload.grid.rows()), (54, 12));
        assert_eq!(current.output_generation, old.output_generation);
        assert_eq!(pane.change_signal.sequence(), sequence);
        assert_eq!(app.main().unwrap().redraw.cause_generation(RedrawCause::Output), output);
        assert!(!app.main_mut().unwrap().adopt_display_changes());
    }
}

/// Drain the seed's returned credit before resizing. A wake must now be for the new layout;
/// leave custody with the real worker through acceptance so local capture cannot mask a miss.
#[test]
fn idle_worker_refit_keeps_the_old_projection_until_the_new_key_arrives() {
    let (mut app, id) = fixture();
    let pane = app.registry.pane(id).unwrap();
    let old = Arc::clone(pane.display_view().unwrap());
    let handles = PaneVtHandles::from_pane_state(pane).with_pane_id(id);
    let mut worker = SnapshotWorker::start(pane);
    worker.service(&handles, || panic!("seed already committed"));
    assert!(worker.wakeups().is_empty());
    app.set_font_size(17.0);
    let pane = app.registry.pane(id).unwrap();
    let key = check_refit(pane, old.key(), "worker");
    assert!(Arc::ptr_eq(&old, pane.display_view().unwrap()));
    assert_eq!(pane.publication.requested_view().unwrap().upgrade().unwrap().key, key);
    worker.wakeups().try_recv().expect("silent worker needs a new wake");
    let mut notified = false;
    worker.service(&handles, || notified = true);
    assert!(notified);
    let pane = app.registry.pane_mut(id).unwrap();
    assert!(Arc::ptr_eq(&old, pane.display_view().unwrap()));
    assert!(pane.adopt_display_view());
    let current = pane.display_view().unwrap();
    assert_eq!(current.key(), key);
    assert!(current.serial > old.serial);
    assert_eq!((current.payload.grid.cols(), current.payload.grid.rows()), (54, 12));
    assert_eq!(current.output_generation, old.output_generation);
    worker.service(&handles, || panic!("returned credit rebuilt idle geometry"));
    worker.finish();
}

/// Hiding or covering the window releases both slots. A font refit still resizes its grid but
/// cannot lease rows again until the matching visibility transition.
#[test]
fn hidden_and_occluded_refits_keep_demand_revoked() {
    for hidden in [true, false] {
        let (mut app, id) = fixture();
        let owner = app.registry.main_window_id.unwrap();
        let pane = app.registry.pane(id).unwrap();
        let before = pane.display_key();
        let witness = Arc::downgrade(pane.display_view().unwrap());
        if hidden {
            app.hide_main_window();
        } else {
            app.handle_window_occlusion(owner, true);
        }
        assert!(witness.upgrade().is_none());
        app.set_font_size(17.0);
        let pane = app.registry.pane(id).unwrap();
        let key = check_refit(pane, before, if hidden { "hidden" } else { "occluded" });
        assert!(pane.display_view().is_none());
        assert!(pane.publication.requested_view().is_none());
        assert!(!pane.publication.has_ready());
        if hidden {
            app.show_main_window();
        } else {
            app.handle_window_occlusion(owner, false);
        }
        let current = app.registry.pane(id).unwrap().display_view().unwrap();
        assert_eq!(current.key().layout_epoch, key.layout_epoch);
        assert_eq!((current.payload.grid.cols(), current.payload.grid.rows()), (54, 12));
    }
}

/// These four writers require native window or renderer metrics. Pin adoption inside the
/// actual resize branch, after the whole resize loop and before its redraw or next gesture.
#[test]
fn native_refits_stage_display_changes_after_all_pty_writes() {
    let mut missing = Vec::new();
    for (source, start, end) in [
        (
            include_str!("window_event.rs"),
            "WindowEvent::Resized(size) =>",
            "request_native_redraw(main_window)",
        ),
        (include_str!("splitter_input.rs"), "if changed {", "active.last_pos ="),
        (
            include_str!("status_line_sync.rs"),
            "if refit {",
            "window.mark_redraw(RedrawCause::Topology)",
        ),
        (
            include_str!("titlebar_band.rs"),
            "fn refit_window_panes(",
            "window.mark_redraw(RedrawCause::Topology)",
        ),
    ] {
        let (_, body) = source.split_once(start).unwrap();
        let (refit, _) = body.split_once(end).unwrap();
        let (_, after) = refit.split_once("resize_panes_to_rects(").unwrap();
        if after.matches("window.adopt_display_changes();").count() != 1 {
            missing.push(start);
        }
    }
    assert!(missing.is_empty(), "expected one adoption in each refit: {missing:?}");
}
