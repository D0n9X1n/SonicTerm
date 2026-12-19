use super::*;
use crate::app::{
    frame_damage::{DirtyClearance, ReceiptCoverage},
    media::InlineMediaPool,
    redraw::{
        redraw_dispatch_tests::{counters_of, paced_owners_in, test_base},
        FrameSettlement, RedrawCause,
    },
    spawn_pane::publish_grid_change,
    visible_frame::{DisplayFrame, FrameUnavailable, LayoutInvalid},
    App, PaneState,
};
use parking_lot::Mutex;
use sonicterm_gpu::core::SurfaceRetryReason;
use sonicterm_grid::grid::Grid;
use sonicterm_render_model::{AckReceipt, AckRows};
use sonicterm_vt::vt::{CaptureStagingPool, Parser};
use std::sync::Arc;
use winit::window::WindowId;

const PANE: PaneId = 7;
const RECT: Rect = Rect { x: 12.0, y: 6.0, w: 80.0, h: 80.0 };

type View = PublishedView<PaneView>;

// A real local publisher gives the adapter precisely the view the worker would hand back.
fn pane() -> PaneState {
    let parser = Parser::new_with_staging_pool(Grid::new(8, 4), None, CaptureStagingPool::new());
    PaneState::new_with_media_pool(Arc::new(Mutex::new(parser)), None, &InlineMediaPool::new())
}

fn publish(pane: &mut PaneState) -> Arc<View> {
    publish_grid_change(&pane.output_generation, &pane.change_signal);
    let key = pane.display_key();
    pane.request_view(key);
    assert!(pane.service_local_view());
    pane.take_ready_view(key).unwrap()
}

fn projection<'view>(ledger: &mut PaneDamage, view: &'view View) -> ProjectedPane<'view> {
    ProjectedPane::begin(0, PANE, RECT, view, ledger).unwrap()
}

fn assemble(
    ledger: &mut PaneDamage,
    view: &View,
    expected: &[usize],
    rows: AckRows,
) -> (DamageTicket, AckReceipt) {
    let projected = projection(ledger, view);
    let source = ProjectedSource {
        search_return: None,
        panes: std::slice::from_ref(&projected),
        images: smallvec::smallvec![MediaSnapshot::default()],
        active: PANE,
        cursor_visible: view.payload.facts.cursor_visible(),
        broadcast: &BTreeSet::new(),
        scrollbar_alpha: &HashMap::new(),
    };
    let receipt = source.lend(|panes| {
        let pane = &panes[0];
        assert_eq!(pane.dirty_live_rows(), expected);
        assert_eq!(pane.viewport_top_abs, view.payload.viewport_top_abs);
        AckReceipt::from_read(0, pane.id, pane.grid, rows)
    });
    (projected.ticket, receipt)
}

// The frozen dirty bits never change; presentation alone controls what another lend reports.
#[test]
fn same_publication_retries_only_the_unpresented_rows() {
    let mut state = pane();
    let view = publish(&mut state);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let partial = AckRows::Rows([1, 3].into_iter().collect());
    let (ticket, receipt) = assemble(&mut ledger, &view, &[0, 1, 2, 3], partial);
    assert_eq!(
        ledger.settle(ticket, &view, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Partial
    );
    // Drain the first receipt so no earlier clearance can mask a dropped or retried attempt.
    let mut parser = state.parser.lock();
    assert!(pending.apply(view.key(), PANE, parser.grid_mut()));
    assert_eq!(parser.grid().dirty_rows().collect::<Vec<_>>(), [0, 2]);
    drop(assemble(&mut ledger, &view, &[0, 2], AckRows::All));
    assert!(!pending.apply(view.key(), PANE, parser.grid_mut()));
    for outcome in [
        FrameSettlement::Failed,
        FrameSettlement::Cached,
        FrameSettlement::Stopped(7),
        FrameSettlement::Settled,
        FrameSettlement::Retry(RedrawCause::AtlasRetry),
        FrameSettlement::SurfaceRetry(SurfaceRetryReason::Timeout),
    ] {
        let (ticket, receipt) = assemble(&mut ledger, &view, &[0, 2], AckRows::All);
        assert_eq!(
            ledger.settle(ticket, &view, outcome, receipt, &pending),
            ReceiptCoverage::Rejected
        );
        assert!(!pending.apply(view.key(), PANE, parser.grid_mut()));
        assert_eq!(parser.grid().dirty_rows().collect::<Vec<_>>(), [0, 2]);
    }
    let (ticket, receipt) = assemble(&mut ledger, &view, &[0, 2], AckRows::All);
    assert_eq!(
        ledger.settle(ticket, &view, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    assert!(pending.apply(view.key(), PANE, parser.grid_mut()));
    assert_eq!(parser.grid().dirty_count(), 0);
    assemble(&mut ledger, &view, &[], AckRows::All);
    assert_eq!(view.payload.grid.dirty_rows().count(), 4);
}

// An intermediate publication can be abandoned even when the producer has cleared every bit.
// The final mask still names both edits, then a presentation-only invalidation of the same text.
#[test]
fn skipped_view_and_dirty_only_change_survive_projection() {
    let mut state = pane();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = publish(&mut state);
    let (ticket, receipt) = assemble(&mut ledger, &first, &[0, 1, 2, 3], AckRows::All);
    assert_eq!(
        ledger.settle(ticket, &first, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Complete { output_generation: first.output_generation }
    );
    state.parser.lock().grid_mut().row_mut(0)[0].ch = 'x';
    let skipped = publish(&mut state);
    assemble(&mut ledger, &skipped, &[0], AckRows::All);
    state.parser.lock().grid_mut().row_mut(2)[0].ch = 'y';
    state.parser.lock().grid_mut().clear_dirty();
    let latest = publish(&mut state);
    let (ticket, receipt) = assemble(&mut ledger, &latest, &[0, 2], AckRows::All);
    assert_eq!(
        ledger.settle(ticket, &latest, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Complete { output_generation: latest.output_generation }
    );
    state.parser.lock().grid_mut().mark_all_dirty();
    let invalidated = publish(&mut state);
    assert_eq!(latest.payload.grid.content_seq(), invalidated.payload.grid.content_seq());
    assemble(&mut ledger, &invalidated, &[0, 1, 2, 3], AckRows::All);
}

// The displayed slots are two history lines and live rows 0 and 1. Even a broad receipt
// must not authorize the producer to clear the hidden live suffix.
#[test]
fn pinned_projection_uses_live_indices_and_keeps_hidden_dirt() {
    let mut state = pane();
    state.parser.lock().grid_mut().scroll_up(2);
    state.pin_viewport_top(Some(0));
    let view = publish(&mut state);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let (ticket, receipt) = assemble(&mut ledger, &view, &[0, 1], AckRows::All);
    assert_eq!(
        ledger.settle(ticket, &view, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Partial
    );
    assert!(pending.apply(view.key(), PANE, state.parser.lock().grid_mut()));
    assert_eq!(state.parser.lock().grid().dirty_rows().collect::<Vec<_>>(), [2, 3]);
    assemble(&mut ledger, &view, &[], AckRows::All);
}

// A worker can publish after assembly without the UI taking that replacement. A receipt
// names only the older committed view, even though the next output is already ready.
#[test]
fn receipt_coverage_does_not_follow_a_ready_replacement() {
    let mut state = pane();
    let view = publish(&mut state);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let (ticket, receipt) = assemble(&mut ledger, &view, &[0, 1, 2, 3], AckRows::All);
    state.parser.lock().grid_mut().row_mut(2)[0].ch = 'x';
    publish_grid_change(&state.output_generation, &state.change_signal);
    assert!(state.service_local_view());
    let committed = state.committed_view(view.key()).unwrap();
    assert!(Arc::ptr_eq(committed, &view));
    assert_eq!(
        ledger.settle(ticket, committed, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    assert!(pending.apply(view.key(), PANE, state.parser.lock().grid_mut()));
    assert_eq!(state.parser.lock().grid().dirty_rows().collect::<Vec<_>>(), [2]);
    let next = state.take_ready_view(view.key()).unwrap();
    assert!(next.output_generation > view.output_generation);
    let (ticket, receipt) =
        assemble(&mut ledger, &next, &[2], AckRows::Rows([2].into_iter().collect()));
    assert_eq!(
        ledger.settle(ticket, &next, FrameSettlement::Presented, receipt, &pending),
        ReceiptCoverage::Complete { output_generation: next.output_generation }
    );
}

// One pane's complete receipt gives no credit to the other pane in the same lend. Give the
// panes different output generations and return their receipts in reverse order.
#[test]
fn receipt_coverage_is_per_pane_not_per_window() {
    let mut first = pane();
    let mut second = pane();
    let active = publish(&mut first);
    publish_grid_change(&second.output_generation, &second.change_signal);
    let background = publish(&mut second);
    assert_ne!(active.output_generation, background.output_generation);
    let mut active_ledger = PaneDamage::default();
    let mut background_ledger = PaneDamage::default();
    let active_pending = DirtyClearance::default();
    let background_pending = DirtyClearance::default();
    let panes = [
        projection(&mut active_ledger, &active),
        ProjectedPane::begin(1, 8, Rect { x: 92.0, ..RECT }, &background, &mut background_ledger)
            .unwrap(),
    ];
    let source = ProjectedSource {
        search_return: None,
        panes: &panes,
        images: [&first, &second]
            .into_iter()
            .map(|pane| pane.inline_images.try_snapshot().unwrap())
            .collect(),
        active: PANE,
        cursor_visible: active.payload.facts.cursor_visible(),
        broadcast: &BTreeSet::new(),
        scrollbar_alpha: &HashMap::new(),
    };
    let (partial, full) = source.lend(|lent| {
        (
            AckReceipt::from_read(
                1,
                lent[1].id,
                lent[1].grid,
                AckRows::Rows([0].into_iter().collect()),
            ),
            AckReceipt::from_read(0, lent[0].id, lent[0].grid, AckRows::All),
        )
    });
    let [front, back] = panes;
    assert_eq!(
        background_ledger.settle(
            back.ticket,
            &background,
            FrameSettlement::Presented,
            partial,
            &background_pending
        ),
        ReceiptCoverage::Partial
    );
    assert_eq!(
        active_ledger.settle(
            front.ticket,
            &active,
            FrameSettlement::Presented,
            full,
            &active_pending
        ),
        ReceiptCoverage::Complete { output_generation: active.output_generation }
    );
    assert!(active_pending.apply(active.key(), PANE, first.parser.lock().grid_mut()));
    assert!(background_pending.apply(background.key(), 8, second.parser.lock().grid_mut()));
    assert_eq!(first.parser.lock().grid().dirty_count(), 0);
    assert_eq!(second.parser.lock().grid().dirty_rows().collect::<Vec<_>>(), [1, 2, 3]);
}

// Each local producer owns a distinct grid and list. Vary the history prefix from zero
// to the whole viewport so a borrowed mask must preserve even an explicitly clean pane.
fn loan_publications(count: usize) -> Vec<(PaneState, Arc<View>)> {
    (0..count)
        .map(|index| {
            let mut state = pane();
            let history = index % 5;
            if history != 0 {
                state.parser.lock().grid_mut().scroll_up(history as u16);
                state.pin_viewport_top(Some(0));
            }
            if index.is_multiple_of(2) {
                state.inline_images.lock().push(sonicterm_render_model::InlineImage {
                    id: PANE + index as u64,
                    row: 0,
                    col: 0,
                    scroll_mark: history as u64,
                    width: 1,
                    height: 1,
                    bgra: Arc::from([0, 0, 0, 255]),
                    kitty: None,
                });
            }
            let view = publish(&mut state);
            let images = state.inline_images.try_snapshot().unwrap();
            assert_eq!(Arc::strong_count(&images.images), 2, "store and probe only");
            (state, view)
        })
        .collect()
}

// Descending IDs distinguish the validated layout from a sorted pane map. Damage ticket
// storage belongs to projection, not to the temporary descriptors lent to the renderer.
fn loan_tickets(owners: &mut [(PaneState, Arc<View>)]) -> Vec<ProjectedPane<'_>> {
    let count = owners.len();
    owners
        .iter_mut()
        .enumerate()
        .map(|(index, (state, view))| {
            let id = PANE + (count - index) as u64;
            let rect = Rect { x: RECT.x + index as f32 * RECT.w, ..RECT };
            ProjectedPane::begin(index, id, rect, view, &mut state.display.damage).unwrap()
        })
        .collect()
}

fn measure_projected_lend(count: usize) -> (u64, usize) {
    let mut owners = loan_publications(count);
    let images: DrawMedia =
        owners.iter().map(|(pane, _)| pane.inline_images.try_snapshot().unwrap()).collect();
    let witnesses: Vec<_> =
        images.iter().map(|list| (Arc::downgrade(&list.images), list.revision)).collect();
    let panes = loan_tickets(&mut owners);
    let active = panes[count / 2].id;
    let broadcast = BTreeSet::from([panes[0].id]);
    let alpha = HashMap::from([(active, 0.75)]);
    let source = ProjectedSource {
        search_return: None,
        panes: &panes,
        images,
        active,
        cursor_visible: panes[count / 2].view.payload.facts.cursor_visible(),
        broadcast: &broadcast,
        scrollbar_alpha: &alpha,
    };
    let mut calls = 0;
    // Inspect borrowed rows directly: dirty_live_rows would allocate a separate result vector.
    let counter = crate::lib_tests::CountAllocations::start();
    source.lend(|lent| {
        calls += 1;
        assert_eq!(lent.len(), count);
        for (index, descriptor) in lent.iter().enumerate() {
            let projected = &panes[index];
            let view = &projected.view.payload;
            assert_eq!(descriptor.id, PANE + (count - index) as u64);
            assert_eq!(descriptor.is_active, index == count / 2);
            assert_eq!(descriptor.is_broadcast_participant, index == 0);
            assert_eq!(descriptor.scrollbar_alpha, if descriptor.is_active { 0.75 } else { 0.0 });
            assert_eq!(descriptor.rect_px, projected_rect_px(projected.rect));
            assert_eq!(descriptor.viewport_top_abs, view.viewport_top_abs);
            let GridRead::Frozen(grid) = descriptor.grid else { panic!("expected frozen grid") };
            assert!(std::ptr::eq(grid, &view.grid));
            let damage = descriptor.live_damage.unwrap();
            assert!(std::ptr::eq(damage, &projected.ticket.damage));
            assert!(damage.iter().eq(0..4 - index % 5));
            assert_eq!(Arc::as_ptr(&descriptor.inline_images), witnesses[index].0.as_ptr());
            assert_eq!(Arc::strong_count(&descriptor.inline_images), 2, "store and descriptor");
            assert_eq!(descriptor.inline_media_revision, witnesses[index].1);
            assert_eq!(
                descriptor.inline_images.first().map(|image| image.id),
                index.is_multiple_of(2).then_some(PANE + index as u64)
            );
        }
    });
    let cost = (counter.count(), counter.peak_bytes());
    drop(counter);
    assert_eq!(calls, 1);
    for (list, _) in &witnesses {
        assert_eq!(list.strong_count(), 1, "only the store survives lending");
    }
    cost
}

/// Every common split, including the final inline slot, must lend without heap descriptors.
#[test]
fn projected_lend_keeps_one_through_eight_panes_inline() {
    let costs = [1, 2, 3, 4, 5, 6, 7, 8].map(measure_projected_lend);
    assert_eq!(costs, [(0, 0); 8], "(allocations, peak bytes) by pane count");
}

/// The spill is also a positive allocator control: one exact descriptor slice, no growth
/// or power-of-two rounding, including just above the inline and larger boundaries.
#[test]
fn projected_lend_spills_once_for_the_exact_descriptor_count() {
    for count in [9, 32, 65] {
        let bytes = count * std::mem::size_of::<FramePane<'_>>();
        assert_eq!(measure_projected_lend(count), (1, bytes), "{count} panes");
    }
}

/// A renderer unwind releases every borrowed list on either side of the inline boundary.
/// Check the sentinel so an assertion panic cannot masquerade as successful cleanup.
#[test]
fn projected_lend_unwind_releases_inline_and_spilled_media_owners() {
    use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

    for count in [8, 9] {
        let mut owners = loan_publications(count);
        let images: DrawMedia =
            owners.iter().map(|(pane, _)| pane.inline_images.try_snapshot().unwrap()).collect();
        let witnesses: Vec<_> =
            images.iter().map(|list| (Arc::downgrade(&list.images), list.revision)).collect();
        let panes = loan_tickets(&mut owners);
        let source = ProjectedSource {
            search_return: None,
            panes: &panes,
            images,
            active: panes[count / 2].id,
            cursor_visible: panes[count / 2].view.payload.facts.cursor_visible(),
            broadcast: &BTreeSet::new(),
            scrollbar_alpha: &HashMap::new(),
        };
        let mut calls = 0;
        let unwind = catch_unwind(AssertUnwindSafe(|| {
            source.lend(|lent| {
                calls += 1;
                assert_eq!(lent.len(), count);
                for (descriptor, (images, revision)) in lent.iter().zip(&witnesses) {
                    assert_eq!(Arc::as_ptr(&descriptor.inline_images), images.as_ptr());
                    assert_eq!(descriptor.inline_media_revision, *revision);
                    assert_eq!(Arc::strong_count(&descriptor.inline_images), 2);
                }
                resume_unwind(Box::new(count));
            });
        }));
        assert_eq!(unwind.unwrap_err().downcast_ref::<usize>(), Some(&count));
        assert_eq!(calls, 1);
        for (list, _) in &witnesses {
            assert_eq!(list.strong_count(), 1, "only the store survives lending");
        }
    }
}

// Hold both locks after collection: lending needs only frozen text and the draw-local lists.
// Distinct pane metadata must follow layout order instead of the active pane's index.
#[test]
fn lender_keeps_per_pane_geometry_facts_and_shared_storage() {
    let mut first = pane();
    first.parser.lock().advance(b"\x1b]4;1;#123456\x07\x1b[6 q");
    let view = publish(&mut first);
    let mut peer = pane();
    let other = publish(&mut peer);
    let mut ledger = PaneDamage::default();
    let mut second = PaneDamage::default();
    let next = Rect { x: 92.0, ..RECT };
    let _parser = first.parser.lock();
    let first_list = first.inline_images.try_snapshot().unwrap();
    let owners = Arc::strong_count(&first_list.images);
    let images =
        smallvec::smallvec![first_list.clone(), peer.inline_images.try_snapshot().unwrap()];
    let _images = first.inline_images.lock();
    let panes = [
        projection(&mut ledger, &view),
        ProjectedPane::begin(1, 8, next, &other, &mut second).unwrap(),
    ];
    let source = ProjectedSource {
        search_return: None,
        panes: &panes,
        images,
        active: 8,
        cursor_visible: other.payload.facts.cursor_visible(),
        broadcast: &BTreeSet::from([PANE]),
        scrollbar_alpha: &HashMap::from([(8, 0.75)]),
    };
    source.lend(|lent| {
        assert_eq!(lent.len(), 2);
        assert_eq!(lent[0].id, PANE);
        assert_eq!(lent[1].id, 8);
        assert!(!lent[0].is_active && lent[1].is_active);
        assert!(lent[0].is_broadcast_participant && !lent[1].is_broadcast_participant);
        assert_eq!(lent[0].rect_px, PixelRect { x: 12, y: 6, w: 80, h: 80 });
        assert_eq!(lent[1].rect_px.x, 92);
        assert_eq!([lent[0].scrollbar_alpha, lent[1].scrollbar_alpha], [0.0, 0.75]);
        assert_eq!(lent[0].cursor_style, CursorStyle::BarSteady);
        assert!(std::ptr::eq(
            lent[0].colors.unwrap(),
            view.payload.facts.color_overrides().unwrap()
        ));
        assert!(lent[1].colors.is_none());
        assert!(std::ptr::eq(
            lent[0].grid.row_at_abs(0).unwrap(),
            view.payload.grid.row_at_abs(0).unwrap()
        ));
        assert!(std::ptr::eq(lent[0].live_damage.unwrap(), &panes[0].ticket.damage));
        assert!(Arc::ptr_eq(&lent[0].inline_images, &first_list.images));
        assert_eq!(lent[0].inline_media_revision, first_list.revision);
    });
    assert_eq!(Arc::strong_count(&first_list.images), owners);
}

// Some(outer) supplies headless geometry; None requires a native owner and renderer.
fn precheck(app: &mut App, owner: WindowId, outer: Option<Rect>) -> Result<bool, FrameUnavailable> {
    if let Some(outer) = outer {
        return app.capture_projected_draw(owner, outer).map(|frame| frame.is_some());
    }
    app.draw_projected(owner, false, false, &BTreeSet::new(), &mut None, |_, _| {
        panic!("no renderer can post clearance")
    })
    .map(|outcome| outcome.is_some())
}

// A real committed pane and an unrelated owner distinguish early rejection from a failed
// attempt. Neither window has a native renderer; only the capture precheck may accept geometry.
fn draw_owners(child: bool) -> (App, WindowId, WindowId) {
    let app = App::new(Default::default(), Default::default(), Default::default())
        .with_capture_staging_pool(CaptureStagingPool::new())
        .with_inline_media_pool(InlineMediaPool::new());
    let (mut app, main, detached) = paced_owners_in(app, test_base());
    for id in [main, detached] {
        let window = app.registry.windows.get_mut(&id).unwrap();
        window.reconcile_display_views();
        window.record_attempt_sync_resets();
        assert_eq!(window.redraw.attempt_sync_resets.len(), 1);
        assert!(window.renderer.is_none());
        assert!(DisplayFrame::capture(window, RECT).unwrap().is_some());
    }
    if child {
        (app, detached, main)
    } else {
        (app, main, detached)
    }
}

fn check_rejected(app: &App, owner: WindowId, peer: WindowId, pending: u64) {
    for id in [owner, peer] {
        let window = &app.registry.windows[&id];
        let counters = counters_of(app, id);
        let count = if id == owner { pending } else { 0 };
        assert_eq!((counters.snapshot_collections, counters.snapshot_pending), (count, count));
        assert_eq!(counters.attempts, 0);
        assert!(window.redraw.attempt_started.is_none() && window.redraw.last_present.is_none());
        assert!(window.retry_not_before.is_none());
        assert_eq!(window.redraw.attempt_sync_resets.is_empty(), id == owner);
    }
}

/// A missing owner is not a pending publication. A missing renderer must skip collection even
/// with a valid committed frame and discard only its own provisional synchronization credit.
#[test]
fn projected_native_draw_requires_owner_and_renderer_before_collection() {
    for child in [false, true] {
        let (mut app, owner, peer) = draw_owners(child);
        let absent = WindowId::from(987654321_u64);
        assert!(!app.registry.windows.contains_key(&absent));
        assert_eq!(precheck(&mut app, absent, None), Err(FrameUnavailable::NoLayout));
        assert_eq!(app.registry.windows[&owner].redraw.attempt_sync_resets.len(), 1);
        assert_eq!(precheck(&mut app, owner, None), Ok(false));
        check_rejected(&app, owner, peer, 0);
    }
}

/// Injecting just the geometry must admit a current publication without spending its credits.
#[test]
fn projected_native_draw_precheck_accepts_current_headless_geometry() {
    for child in [false, true] {
        let (mut app, owner, peer) = draw_owners(child);
        assert_eq!(precheck(&mut app, owner, Some(RECT)), Ok(true));
        let counters = counters_of(&app, owner);
        assert_eq!((counters.snapshot_collections, counters.snapshot_pending), (1, 0));
        assert_eq!(counters_of(&app, peer).snapshot_collections, 0);
        for id in [owner, peer] {
            assert_eq!(app.registry.windows[&id].redraw.attempt_sync_resets.len(), 1);
            assert!(app.registry.windows[&id].redraw.attempt_started.is_none());
        }
    }
}

/// With headless geometry, a valid frame reaches capture but a superseded lease is pending,
/// not contention or a failed render. Only the affected owner's reset credit may be discarded.
#[test]
fn projected_native_draw_precheck_cleans_pending_leases() {
    for child in [false, true] {
        let (mut app, owner, peer) = draw_owners(child);
        let active = app.__test_child_active_pane(owner).unwrap();
        app.registry.windows[&owner].panes[&active].display_changed();
        assert_eq!(precheck(&mut app, owner, Some(RECT)), Ok(false));
        check_rejected(&app, owner, peer, 1);
    }
}

/// A broken leaf and a closing tab preserve distinct errors without starting a collection.
#[test]
fn projected_native_draw_precheck_preserves_structural_and_closing_errors() {
    for child in [false, true] {
        for closing in [false, true] {
            let (mut app, owner, peer) = draw_owners(child);
            let active = app.__test_child_active_pane(owner).unwrap();
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let reason = if closing {
                window.tabs = Default::default();
                FrameUnavailable::NoLayout
            } else {
                let _removed = window.panes.remove_for_test(&active).unwrap();
                FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingPane(active))
            };
            assert_eq!(precheck(&mut app, owner, Some(RECT)), Err(reason));
            check_rejected(&app, owner, peer, 0);
        }
    }
}

/// The real renderer needs a native surface. Pin its exact call and return boundaries without
/// manufacturing a device, a successful presentation, parser custody or a second settlement.
#[test]
fn projected_native_draw_orders_the_single_snapshot_call_and_return() {
    let (code, bare) =
        crate::app::source_scan_support::code_views(include_str!("frame_projection.rs"));
    let stripped: String = bare.split_whitespace().collect();
    let (_, compact) = stripped.split_once("implApp{").expect("shared projected draw adapter");
    let mut rest = compact;
    for step in [
        "::pane_area",
        ".present_projected(",
        ".laid_out_widths()",
        ".begin_frame_fonts()",
        ".measure_tab_widths(",
        ".set_render_timing_label(",
        "marker.enter()",
        ".render_snapshot_releasing(",
        "letreturned_at=",
        ".then(Instant::now)",
        ".set(Some(returned_at))",
        "marker.exit_at(returned_at)",
        "settle_tab_widths(",
        ".observe_frame(",
    ] {
        assert_eq!(compact.matches(step).count(), 1, "expected once: {step}");
        rest = rest.split_once(step).unwrap_or_else(|| panic!("out of order: {step}")).1;
    }
    assert_eq!(compact.matches(".capture_display_frame(").count(), 1);
    assert!(compact.contains(".discard_sync_resets()"));
    let (before, after) = compact.split_once(".render_snapshot_releasing(").unwrap();
    for input in [
        "Result<Option<PresentOutcome>,FrameUnavailable>",
        "broadcast:&BTreeSet<",
        "timing:&mutOption<",
        "post:implFnMut(",
        ".present_projected(owner,&frame,broadcast,&scrollbar_alpha,",
        "source.search_return",
        "source.cursor_visible",
        ".render_marker(owner)",
        ".main_window_id==Some(owner)",
        ".palette_attached_window",
        "ifmain{attached.is_none()}else{attached==Some(owner)}",
        ".then_some(&mutself.interaction.command_palette)",
        "frame.entries[frame.active_pos]",
        ".view.payload.viewport_top_abs",
        "frame.tab_index",
        ".search.as_ref()",
        "process_privileged,hold_tab_widths,",
    ] {
        assert!(before.contains(input), "missing owner input: {input}");
    }
    let label = code.split_once(".set_render_timing_label(").unwrap().1.split_once(");").unwrap().0;
    let label: String = label.split_whitespace().collect();
    assert_eq!(label, "ifmain{\"main\"}else{\"child\"}");
    let (args, returned) = after.split_once(");").unwrap();
    for argument in [
        "&fonts,source,",
        "theme,",
        "cursor_visible,",
        ".selection.as_ref()",
        ".copy_mode.as_ref()",
        ".tabs,",
        "process_privileged,",
        "search,",
        "palette,",
        ".ime)",
        "viewport_top_abs,",
        ".notification.as_ref()",
        ".to_cells()",
        ".link_preview.as_ref()",
    ] {
        assert!(args.contains(argument), "missing draw argument: {argument}");
    }
    let (gate, settlement) = returned.split_once(".then(Instant::now)").unwrap();
    assert_eq!(
        gate,
        "letreturned_at=(marker.is_some()||matches!(frame_outcome.outcome,PresentOutcome::Presented)\
         &&search_return.is_some())"
    );
    let write = settlement.split_once(".set(Some(returned_at))").unwrap().0;
    assert!(write.contains("PresentOutcome::Presented") && write.contains("search_return"));
    let (boundary, recovery) = returned.split_once("settle_tab_widths(").unwrap();
    assert_eq!(boundary.matches("Instant::now").count(), 1);
    assert!(recovery.contains(".gpu_recovery") && recovery.contains(".device_generation()"));
    assert!(recovery.contains("&frame_outcome.outcome"));
    assert!(compact.contains(",post,") || compact.contains(",post)"));
    for forbidden in [
        ".lock(",
        ".try_lock",
        ".parser",
        ".inline_images",
        ".try_collect",
        "event_loop_proxy",
        "guard_custody",
        "GuardCustody",
        "DispatchClock",
        ".rendered_at(",
        ".render_releasing(",
        ".render_with_outcome(",
        ".render(",
        ".into_render_result(",
        "FrameOutcome{",
        "FrameOutcome::",
        "Some(PresentOutcome::",
        ".snapshot_window_redraw(",
        ".complete_window_redraw(",
        ".settle_projected(",
    ] {
        assert!(!compact.contains(forbidden), "unexpected native draw operation: {forbidden}");
    }
}
