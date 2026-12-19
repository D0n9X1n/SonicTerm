//! Exercise matrix attribution through the admitted projection, with no native device or counters.

use super::*;
use crate::app::{
    media::InlineMediaPool,
    pty_test_support::isolated,
    redraw::redraw_dispatch_tests::{at_ms, fake_now, set_fake_now, test_base},
    visible_frame::DisplayFrame,
};
use sonicterm_gpu::{
    core::{FrameOutcome, PaneLayoutSnapshot, PresentOutcome, SkipReason},
    graphics_ledger::GraphicsLedgerHandle,
};
use sonicterm_render_model::SnapshotSource;
use sonicterm_ui::pane::Rect;
use sonicterm_vt::vt::CaptureStagingPool;
use std::cell::RefCell;
use winit::window::WindowId;

// Supply only the missing renderer's observations. The ledger is a real handle, not a
// numeric stand-in: two renderers can have identical byte totals and device generations.
#[derive(Clone)]
pub(super) struct Observation {
    owner: WindowId,
    pub(super) ledger: GraphicsLedgerHandle,
    pub(super) generation: u64,
    pub(super) sequence: u64,
    pub(super) usable: bool,
    pub(super) layout: Option<PaneLayoutSnapshot>,
    pub(super) surface: (u32, u32),
}

thread_local! {
    static RENDERER: RefCell<Option<Observation>> = const { RefCell::new(None) };
}

pub(super) fn observation(owner: WindowId) -> Option<Observation> {
    RENDERER.with_borrow(|slot| slot.as_ref().filter(|sample| sample.owner == owner).cloned())
}

// Use the lent split's real hit test, not the reported layout's idea of which cell was hit.
// Keep the surface check independent: a pane can extend beyond the drawable surface.
pub(super) fn hit(frame: &DisplayFrame, pixel: (f32, f32)) -> Option<(u64, u16, u16)> {
    frame
        .projected_cell_at(pixel, (10.0, 20.0), [0.0; 4], frame.projected_surface_size())
        .map(|(entry, row, col)| (entry.id, row, col))
}

struct RendererScope;

impl Drop for RendererScope {
    // Lifecycle: clear even on unwind so no other attempt inherits headless observations.
    fn drop(&mut self) {
        RENDERER.set(None);
    }
}

// The target is absolute row 2 but live row 1. Seed one history row before arming,
// then publish conflicting output after capture without letting the UI adopt it.
fn attempt(case: &str, outcome: PresentOutcome) {
    let base = test_base();
    set_fake_now(base);
    let mut app = App::new(Default::default(), Default::default(), Default::default())
        .with_capture_staging_pool(CaptureStagingPool::new())
        .with_inline_media_pool(InlineMediaPool::new());
    app.frame_counters = None;
    app.__test_set_dispatch_clock(fake_now);
    let main_pane = app.__test_seed_tab("main");
    let main = app.__test_main_window_id().unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    let preserve_main = matches!(case, "child preserves main" | "rejected child");
    let owner = if case == "child" || preserve_main { child } else { main };
    let outer = Rect::new(16.0, 37.0, 1600.0, 480.0);
    assert!(app.__test_set_child_pane_viewport(owner, outer, 10.0, 20.0));
    assert!(app.__test_child_split_active_right(owner));
    let active = app.__test_child_active_pane(owner).unwrap();
    let mut worker = app.__test_pane_worker(owner, active).unwrap();
    worker.batch(b"\x1b[1S", base);
    let pane = app.registry.pane_mut(active).unwrap();
    assert!(pane.adopt_display_view_at(base));
    if case == "pinned" {
        pane.pin_viewport_top(Some(0));
    }
    let grid = &pane.display_view().unwrap().payload.grid;
    assert_eq!(grid.scrollback_len(), 1);
    let mut identity = (grid.scrollback_evicted(), grid.screen_epoch(), grid.size_generation());
    let target = match case {
        "wrong row" => (3, 2, 'x'),
        "wrong column" => (2, 3, 'x'),
        "wrong character" => (2, 2, 'z'),
        _ => (2, 2, 'x'),
    };
    match case {
        "eviction" => identity.0 += 1,
        "screen" => identity.1 += 1,
        "resize" => identity.2 += 1,
        _ => {}
    }
    // One child case arms the very same pane as main so a foreign ID cannot explain rejection.
    // The other leaves the actual main pane armed throughout the child draw.
    let watched = if preserve_main { main_pane } else { active };
    if case == "child" {
        app.registry.main_window_id = Some(owner);
    }
    app.arm_pane_matrix_echo(watched, target, identity);
    assert!(app.diagnostics.matrix_echo.is_some());
    app.registry.main_window_id = Some(main);
    let later_echo = case == "live only";
    worker.batch(
        if later_echo { b"\x1b[3;3Hw\x1b[2;3Hyq" } else { b"\x1b[3;3Hw\x1b[2;3Hxq" },
        at_ms(base, 1),
    );
    assert!(app.registry.pane_mut(active).unwrap().adopt_display_view_at(at_ms(base, 1)));
    let window = &app.registry.windows[&owner];
    assert!(window.renderer.is_none());
    let frame = DisplayFrame::capture(window, outer).unwrap().unwrap();
    assert_eq!((frame.active_pos, frame.entries.len()), (1, 2));
    let entry = &frame.entries[1];
    assert_eq!(entry.id, active);
    let frozen = &entry.view.payload.grid;
    let stamp = frozen.row_content_seq_at_abs(2).unwrap();
    assert_ne!(stamp, 0);
    assert_eq!(entry.view.payload.viewport_top_abs, (case == "pinned").then_some(0));
    worker.batch(if later_echo { b"\x1b[2;3Hx" } else { b"\x1b[2;3Hy" }, at_ms(base, 2));
    assert!(frame.is_current(window));
    let parsers = [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].parser));
    let images =
        [0, 1].map(|index| Arc::clone(&window.panes[&frame.entries[index].id].inline_images));
    set_fake_now(at_ms(base, 100));
    assert!(app.admit_published_redraw(owner, active, entry.view.key()));

    let prior = if matches!(case, "overflow" | "saturated") { u64::MAX } else { 40 };
    let layout = PaneLayoutSnapshot {
        id: active,
        origin_x_logical: entry.rect.x,
        origin_y_logical: entry.rect.y,
        w_logical: entry.rect.w,
        h_logical: entry.rect.h,
        cell_w_logical: 10.0,
        cell_h_logical: 20.0,
        cols: frozen.cols(),
        rows: frozen.rows(),
    };
    let center = (entry.rect.x + 25.0, entry.rect.y + 30.0);
    assert_eq!(hit(&frame, center), Some((active, 1, 2)));
    let _scope = RendererScope;
    let before = Observation {
        owner,
        ledger: GraphicsLedgerHandle::default(),
        generation: 7,
        sequence: prior,
        usable: case != "lost before",
        layout: None,
        surface: frame.projected_surface_size(),
    };
    assert!(RENDERER.replace(Some(before)).is_none());
    let mut after = observation(owner).unwrap();
    if case == "missing before" {
        RENDERER.set(None);
    }
    // Lock order: hold both parsers through proof lookup and the image stores inside render.
    // Each test runs in a bounded child to catch blocking live reads.
    let live = parsers.each_ref().map(|parser| parser.lock());
    let live_grid = live[1].grid();
    assert_ne!(live_grid.row_content_seq_at_abs(2), Some(stamp));
    assert_eq!(live_grid.row_at_abs(2).unwrap()[2].ch, if later_echo { 'x' } else { 'y' });
    let later_receipt = AckReceipt::of(1, active, live_grid, AckRows::All);
    let expected = FrameSettlement::of(&outcome);
    let mut original_owner = None;
    let mut original_anchor = None;
    let mut posts = Vec::new();
    let previous = Some((40, stamp));
    if case.starts_with("prior ") || preserve_main {
        app.diagnostics.matrix_echo.as_mut().unwrap().presented = previous;
        assert_eq!(app.pane_matrix_presented(watched, target.0), previous);
    }
    if case == "prior busy images" {
        // A failed final probe cannot carry a previous main dispatch's proof forward.
        let _writer = images[1].lock();
        let missed = app.present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |_, _| panic!("busy store reached renderer"),
            |_, _| panic!("busy store posted a ticket"),
        );
        assert_eq!(
            missed.unwrap_err(),
            crate::app::visible_frame::FrameUnavailable::Contended {
                pane_id: active,
                images: true,
            }
        );
        assert_eq!(app.pane_matrix_presented(active, target.0), None);
        return;
    }
    if matches!(case, "prior stale before projection" | "rejected child") {
        app.registry.pane(active).unwrap().display_changed();
        assert!(!frame.is_current(&app.registry.windows[&owner]));
        let result = app
            .present_projected(
                owner,
                &frame,
                &Default::default(),
                &Default::default(),
                |_, _| panic!("stale projection must not render"),
                |_, _| panic!("stale projection must not post"),
            )
            .unwrap();
        assert!(result.is_none());
        assert_eq!(app.pane_matrix_presented(active, target.0), None);
        if preserve_main {
            assert_eq!(app.pane_matrix_presented(main_pane, target.0), previous);
        }
        return;
    }
    let result = app
        .present_projected(
            owner,
            &frame,
            &Default::default(),
            &Default::default(),
            |app, source| {
                let _media = images.each_ref().map(|store| store.try_lock().unwrap());
                if preserve_main {
                    assert_eq!(app.pane_matrix_presented(main_pane, target.0), previous);
                } else if !case.starts_with("prior ") {
                    assert_eq!(app.pane_matrix_presented(active, target.0), None);
                }
                assert_eq!(source.active, active);
                assert!(source.panes[1].belongs_to(entry));
                let receipts = source.lend(|panes| {
                    let [back, front] = panes else { panic!("both visible panes must be lent") };
                    assert!(!back.is_active && front.is_active && front.id == active);
                    assert!(
                        matches!(front.grid, GridRead::Frozen(view) if std::ptr::eq(view, frozen))
                    );
                    assert_eq!(
                        front.grid.row_at_abs(2).unwrap()[2].ch,
                        if later_echo { 'y' } else { 'x' }
                    );
                    let sibling = AckReceipt::from_read(0, back.id, back.grid, AckRows::All);
                    let mut receipt = AckReceipt::from_read(1, active, front.grid, AckRows::All);
                    match case {
                        "full" => return vec![sibling, receipt],
                        "no receipt" | "prior no receipt" => return vec![],
                        "sibling only" => return vec![sibling],
                        "sparse" => receipt.rows = AckRows::Rows([1].into_iter().collect()),
                        "omitted" | "prior omitted" => {
                            receipt.rows = AckRows::Rows([2].into_iter().collect())
                        }
                        "duplicate" => return vec![receipt.clone(), receipt],
                        "unordered" => return vec![receipt, sibling],
                        "bad sibling" => {
                            let mut invalid = sibling;
                            invalid.grid_identity += 1;
                            return vec![invalid, receipt];
                        }
                        "index" => receipt.index = 0,
                        "pane" => receipt.pane_id = back.id,
                        "grid" => receipt.grid_identity += 1,
                        "revision" => receipt.revision += 1,
                        "dirty" => receipt.dirty_generation += 1,
                        "live receipt" => receipt = later_receipt,
                        _ => {}
                    }
                    vec![receipt]
                });
                after.sequence = 41;
                after.usable = true;
                after.layout = Some(layout);
                match case {
                    "lost after" => after.usable = false,
                    "ledger" => {
                        // Only the pending attempt may keep the outgoing renderer's ledger alive.
                        RENDERER.set(None);
                        drop(after.ledger);
                        after.ledger = GraphicsLedgerHandle::default();
                    }
                    "generation" => after.generation += 1,
                    "unchanged" | "saturated" => after.sequence = prior,
                    "regressed" => after.sequence = prior - 1,
                    "jump" => after.sequence = prior + 2,
                    "overflow" => after.sequence = 0,
                    "missing layout" => after.layout = None,
                    "clipped" => after.surface.0 = center.0 as u32,
                    "hit row" => after.layout.as_mut().unwrap().origin_y_logical += 20.0,
                    "hit column" => after.layout.as_mut().unwrap().origin_x_logical += 10.0,
                    "hit sibling" => {
                        after.layout.as_mut().unwrap().origin_x_logical = frame.entries[0].rect.x
                    }
                    "hidden" => app.__test_set_main_hidden(true),
                    "inactive" => assert!(app.__test_set_active_pane(0, frame.entries[0].id)),
                    "main replaced" => app.registry.main_window_id = Some(child),
                    "viewport" => {
                        let pane = app.registry.pane_mut(active).unwrap();
                        original_anchor = Some(pane.viewport_anchor);
                        pane.viewport_anchor.release(&mut pane.viewport_top_abs);
                    }
                    "owner replaced" => {
                        let pane = app.registry.pane_mut(active).unwrap();
                        original_owner = Some(std::mem::take(&mut pane.read_identity));
                    }
                    "rearm" => app.arm_pane_matrix_echo(active, target, identity),
                    "superseded" => {
                        app.arm_pane_matrix_echo(active, target, identity);
                        assert_eq!(app.pane_matrix_presented(active, target.0), None);
                        app.diagnostics.matrix_echo.as_mut().unwrap().presented = Some((42, stamp));
                        assert_eq!(app.pane_matrix_presented(active, target.0), Some((42, stamp)));
                    }
                    "stale" | "prior stale" => app.registry.pane(active).unwrap().display_changed(),
                    "revoked" => {
                        // Identical publication and receipt, but a second projection spends a new ticket.
                        drop(frame.project(app.registry.windows.get_mut(&owner).unwrap()).unwrap());
                    }
                    _ => {}
                }
                RENDERER.set((case != "missing after").then_some(after));
                set_fake_now(at_ms(base, 107));
                FrameOutcome { outcome, receipts }
            },
            |pane, _| {
                posts.push(pane);
                true
            },
        )
        .unwrap()
        .expect("admitted frame must reach the callback");
    assert_eq!(FrameSettlement::of(&result), expected);
    if preserve_main {
        assert_eq!(posts.contains(&active), expected == FrameSettlement::Presented);
        assert_eq!(app.registry.main_window_id, Some(main));
        assert_eq!(app.pane_matrix_presented(main_pane, target.0), previous);
        return;
    }
    // Restore lookup eligibility so a transient ownership failure cannot hide stored credit.
    if let Some(anchor) = original_anchor {
        app.registry.pane_mut(active).unwrap().viewport_anchor = anchor;
    }
    if let Some(identity) = original_owner {
        app.registry.pane_mut(active).unwrap().read_identity = identity;
    }
    app.registry.main_window_id = Some(owner);
    app.__test_set_main_hidden(false);
    assert!(app.__test_set_active_pane(0, active));
    let presented = app.pane_matrix_presented(active, target.0);
    app.registry.main_window_id = Some(main);
    drop(live);
    assert!(app.frame_counters.is_none());
    if matches!(case, "active only" | "full" | "sparse") {
        assert!(posts.contains(&active), "active receipt must have settled");
        assert_eq!(presented, Some((41, stamp)), "{case}");
        assert_eq!(app.pane_matrix_presented(active, target.0 + 1), None);
        app.arm_pane_matrix_echo(active, target, identity);
        assert_eq!(app.pane_matrix_presented(active, target.0), None);
    } else if case == "superseded" {
        assert_eq!(presented, Some((42, stamp)), "{expected:?}");
    } else {
        assert_eq!(presented, None, "{case}");
    }
}

/// A rejected main draw must retire the prior proof, even if projection rejects the
/// lease before calling the renderer or the accepted row mask omits the target.
#[test]
fn projected_matrix_echo_rejected_main_clears_existing_proof() {
    if isolated() {
        return;
    }
    for case in [
        "prior busy images",
        "prior stale before projection",
        "prior stale",
        "prior no receipt",
        "prior omitted",
    ] {
        attempt(case, PresentOutcome::Presented);
    }
    attempt("prior cached", PresentOutcome::CachedReblit);
    attempt("prior failed", PresentOutcome::Failed(anyhow::anyhow!("not presented")));
}

/// A child cannot clear or replace main's proof, even on early rejection or render failure.
#[test]
fn projected_matrix_echo_child_preserves_existing_main_proof() {
    if isolated() {
        return;
    }
    attempt("child preserves main", PresentOutcome::Presented);
    attempt("rejected child", PresentOutcome::Presented);
    attempt("child preserves main", PresentOutcome::Failed(anyhow::anyhow!("not presented")));
}

/// The same target can be armed and credited again inside render. Neither a late
/// success nor a late failure belongs to that replacement watch.
#[test]
fn projected_matrix_echo_superseded_attempt_preserves_newer_proof() {
    if isolated() {
        return;
    }
    attempt("superseded", PresentOutcome::Presented);
    attempt("superseded", PresentOutcome::Failed(anyhow::anyhow!("not presented")));
}

/// Both full and partial accepted coverage prove the frozen row, not a later live write.
#[test]
fn projected_matrix_echo_credits_frozen_active_row_without_counters() {
    if isolated() {
        return;
    }
    for case in ["active only", "full", "sparse"] {
        attempt(case, PresentOutcome::Presented);
    }
}

/// A real present cannot prove the wrong cell, a different dispatch or a withdrawn frame.
#[test]
fn projected_matrix_echo_requires_current_owner_target_and_view() {
    if isolated() {
        return;
    }
    for case in [
        "child",
        "live only",
        "wrong row",
        "wrong column",
        "wrong character",
        "eviction",
        "screen",
        "resize",
        "pinned",
        "viewport",
        "hidden",
        "inactive",
        "main replaced",
        "owner replaced",
        "rearm",
        "stale",
    ] {
        attempt(case, PresentOutcome::Presented);
    }
}

/// The exact active ticket must settle. Even a valid active receipt cannot rescue a malformed group.
#[test]
fn projected_matrix_echo_requires_accepted_drawn_row() {
    if isolated() {
        return;
    }
    for case in [
        "no receipt",
        "sibling only",
        "omitted",
        "duplicate",
        "unordered",
        "bad sibling",
        "index",
        "pane",
        "grid",
        "revision",
        "dirty",
        "live receipt",
        "revoked",
    ] {
        attempt(case, PresentOutcome::Presented);
    }
}

/// One usable renderer must advance exactly once and hit the requested cell on its surface.
#[test]
fn projected_matrix_echo_requires_renderer_continuity_and_hit() {
    if isolated() {
        return;
    }
    for case in [
        "missing before",
        "missing after",
        "lost before",
        "lost after",
        "ledger",
        "generation",
        "unchanged",
        "regressed",
        "jump",
        "overflow",
        "saturated",
        "missing layout",
        "clipped",
        "hit row",
        "hit column",
        "hit sibling",
    ] {
        attempt(case, PresentOutcome::Presented);
    }
}

/// Sequence progress and a matching receipt cannot substitute for a typed presentation.
#[test]
fn projected_matrix_echo_rejects_nonpresentations() {
    if isolated() {
        return;
    }
    for outcome in [
        PresentOutcome::CachedReblit,
        PresentOutcome::Skipped(SkipReason::Unchanged),
        PresentOutcome::AtlasRetry,
        PresentOutcome::Failed(anyhow::anyhow!("not presented")),
    ] {
        attempt("nonpresented", outcome);
    }
}
