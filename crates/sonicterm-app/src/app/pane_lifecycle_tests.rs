//! Exercise the production pane map, headless windows and the real single-producer handoff.

use crate::app::{
    tear_out::TearOutSource, App, Config, Grid, Keymap, Mutex, PaneState, Parser, Theme,
};
use sonicterm_mcp_server::test_support::SignalProbe;
use sonicterm_types::PaneExitStatus;
use std::sync::{atomic::Ordering, Arc};

fn app() -> App {
    App::new(Theme::default(), Config::default(), Keymap::default())
}

/// A launch error is already in the parser before the pane has any worker or output generation.
#[test]
fn workerless_seed_and_direct_changes_do_not_fake_pty_output() {
    let parser = Arc::new(Mutex::new(Parser::new(Grid::new(40, 4))));
    crate::app::pane_exit::write_local_line(&parser, "not launched");
    let mut pane = PaneState::new(parser, None);
    pane.activate_display();
    let initial = pane.display_view().unwrap().clone();
    assert_eq!(initial.payload.grid.row_at_abs(1).unwrap()[0].ch, 'n');
    assert_eq!(initial.output_generation, 0);
    let signal = pane.change_signal.sequence();
    pane.parser.lock().grid_mut().mark_all_dirty();
    pane.display_changed();
    assert!(pane.adopt_display_view(), "a matching replacement returns one credit");
    assert!(!pane.adopt_display_view(), "idle demand cannot return the same credit twice");
    let next = pane.display_view().unwrap();
    assert!(next.serial > initial.serial);
    assert!(next.payload.grid.dirty_generation() > initial.payload.grid.dirty_generation());
    assert_eq!(next.output_generation, 0);
    assert_eq!(pane.change_signal.sequence(), signal);
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
}

/// Renumbering a tab revokes clipboard consent, not display ownership. Repeated revocation
/// must neither hide the committed frame nor strand the next workerless publication.
#[test]
fn display_demand_survives_tab_position_revocation() {
    let mut app = app();
    let id = app.__test_seed_tab("main");
    let window = app.main_mut().unwrap();
    let pane = &window.panes[&id];
    let key = pane.display_key();
    let consent = pane.read_identity.owner_epoch();
    assert!(pane.committed_view(key).is_some(), "display {key:?}, consent {consent}");
    let frame = Arc::clone(pane.display_view().unwrap());
    for _ in 0..2 {
        window.revoke_tab_positions(0..1);
        let pane = &window.panes[&id];
        assert_ne!(pane.read_identity.owner_epoch(), consent);
        assert_eq!(key, pane.display_key());
        assert!(Arc::ptr_eq(&frame, pane.display_view().unwrap()));
    }
    let pane = window.panes.get_mut(&id).unwrap();
    pane.display_changed();
    assert!(pane.adopt_display_view());
    assert!(pane.display_view().unwrap().serial > frame.serial);
}

/// Staging geometry and changing the viewport must keep the previous projection while busy.
/// The next explicit opportunity can accept the replacement without another byte of output.
#[test]
fn pending_projection_keeps_the_committed_view_without_waiting() {
    let mut app = app();
    let id = app.__test_seed_tab("main");
    app.__test_grow_pane_scrollback(id, 40);
    let pane = app.registry.pane_mut(id).unwrap();
    pane.pin_viewport_top(Some(1));
    pane.adopt_display_view();
    let pinned = pane.display_view().unwrap().clone();
    assert_eq!(pinned.payload.grid.view_top_abs(), 1);
    let parser = pane.parser.clone();
    let mut busy = parser.lock();
    busy.resize(40, 10);
    pane.display_resized();
    pane.resize_pty(id, 40, 10, (0, 0));
    assert!(pane.release_viewport());
    assert!(!pane.adopt_display_view(), "a busy local writer cannot advance the commit");
    assert!(Arc::ptr_eq(&pinned, pane.display_view().unwrap()));
    drop(busy);
    assert!(pane.adopt_display_view(), "the release callback can service pending demand");
    let live = pane.display_view().unwrap();
    assert_eq!((live.payload.grid.cols(), live.payload.grid.rows()), (40, 10));
    assert_eq!(live.payload.viewport_top_abs, None);
    assert!(live.key().layout_epoch > pinned.key().layout_epoch);
    assert!(live.key().viewport_write > pinned.key().viewport_write);
    assert_eq!(live.output_generation, pinned.output_generation);
}

/// Tab switches and zoom change demand only for panes actually shown by the tree.
#[test]
fn inactive_and_zoomed_away_panes_release_views_and_reactivate() {
    let mut app = app();
    let child = app.__test_seed_child_window(&["first", "second"]);
    let second = app.__test_child_active_pane(child).unwrap();
    let original = Arc::downgrade(app.registry.pane(second).unwrap().display_view().unwrap());
    assert!(app.__test_invoke_activate_tab_in_child(child, 0));
    assert!(original.upgrade().is_none());
    let first = app.__test_child_active_pane(child).unwrap();
    assert!(app.__test_child_split_active_right(child));
    let split = app.__test_child_active_pane(child).unwrap();
    assert!(app.registry.pane(first).unwrap().display_view().is_some());
    assert!(app.__test_invoke_toggle_active_pane_zoom_in_child(child));
    assert!(app.registry.pane(first).unwrap().display_view().is_none());
    assert!(app.registry.pane(split).unwrap().display_view().is_some());
    assert!(app.__test_invoke_toggle_active_pane_zoom_in_child(child));
    assert!(app.registry.pane(first).unwrap().display_view().is_some());
    assert!(app.__test_invoke_activate_tab_in_child(child, 1));
    assert!(app.registry.pane(first).unwrap().display_view().is_none());
    assert!(app.registry.pane(second).unwrap().display_view().is_some());
}

/// Detach revokes both publication slots. A rollback or successful transfer must never use
/// the old owner's identity, even when the parser, pane id and PTY generation are unchanged.
#[test]
fn rollback_and_reparent_renew_display_ownership() {
    let mut app = app();
    let id = app.__test_seed_tab("moving");
    let owner = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["other"]);
    // The production transfer checks for real destination geometry even on a headless window.
    assert!(app.__test_set_child_pane_viewport(
        child,
        sonicterm_ui::pane::Rect::new(0., 0., 800., 240.),
        10.,
        10.,
    ));
    let pane = app.registry.pane_mut(id).unwrap();
    let old = pane.display_view().unwrap();
    let old_epoch = old.key().owner_epoch;
    let witness = Arc::downgrade(old);
    let detached = app.detach_for_tear_out(TearOutSource::Main(owner), 0).unwrap();
    assert!(witness.upgrade().is_none());
    app.rollback_detached_tab(detached);
    let restored = app.registry.pane(id).unwrap().display_view().unwrap().key();
    assert_ne!(restored.owner_epoch, old_epoch);
    let (tab, state, panes) = app.detach_tab_state(0).unwrap();
    assert!(panes.get(&id).unwrap().display_view().is_none());
    app.attach_to_child(child, 0, tab, state, panes).unwrap();
    assert_eq!(app.__test_child_active_pane(child), Some(id));
    let moved = app.registry.pane(id).unwrap().display_view().unwrap().key();
    assert_ne!(moved.owner_epoch, restored.owner_epoch);
    assert_eq!(moved.incarnation, restored.incarnation);
}

/// A local receipt has no worker to consume its wake. Drive the release-event boundary
/// with an idle publication: no new generation, media access or redraw is needed to clear it.
#[test]
fn local_receipt_release_retires_only_drawn_rows_without_another_publication() {
    use crate::app::frame_damage::{PaneDamage, ReceiptCoverage};
    use crate::app::redraw::FrameSettlement;
    use crate::app::window_state::window_redraw_requests;
    use sonicterm_render_model::{AckReceipt, AckRows, GridRead};

    for exited in [false, true] {
        let mut app = app();
        let pane_id = app.__test_seed_tab("local");
        // Only a delivered release can retry this service; there is no output to wake it.
        if exited {
            app.handle_pane_process_exited(pane_id, PaneExitStatus::Code(1));
        }
        let pane = app.registry.pane(pane_id).unwrap();
        let view = Arc::clone(pane.display_view().unwrap());
        let mut ledger = PaneDamage::default();
        let ticket = ledger.begin(0, pane_id, &view).unwrap();
        let receipt = AckReceipt::from_read(
            0,
            pane_id,
            GridRead::Frozen(&view.payload.grid),
            AckRows::Rows([1].into_iter().collect()),
        );
        let parser = Arc::clone(&pane.parser);
        let images = Arc::clone(&pane.inline_images);
        let signal = Arc::clone(&pane.change_signal);
        let sequence = signal.sequence();
        let requests = window_redraw_requests();
        let guard = parser.lock();
        let _images = images.lock();
        assert!(guard.grid().is_row_dirty(1));
        assert_eq!(
            pane.publication.settle_damage(
                0,
                pane_id,
                &mut ledger,
                ticket,
                FrameSettlement::Presented,
                receipt,
            ),
            ReceiptCoverage::Partial
        );
        assert!(guard.grid().is_row_dirty(1), "settlement must not access the parser");
        // The receipt schedules the first turn while both resources are held. Delivery
        // cannot consume it until the parser becomes available.
        let mut first = None;
        pane.schedule_local_clearance(|token| {
            first = Some(token);
            true
        });
        app.handle_local_view_released(pane_id, first.unwrap());
        drop(guard);
        let mut retry = None;
        signal.reader_released(|token| {
            retry = Some(token);
            true
        });
        let retry = retry.expect("busy parser must leave receipt service armed");
        app.handle_local_view_released(pane_id, first.unwrap());
        assert!(parser.lock().grid().is_row_dirty(1));
        app.handle_local_view_released(pane_id, retry);
        let pane = app.registry.pane(pane_id).unwrap();
        let guard = parser.lock();
        assert!(!guard.grid().is_row_dirty(1));
        assert!(guard.grid().is_row_dirty(0));
        assert!(Arc::ptr_eq(pane.display_view().unwrap(), &view));
        assert_eq!(signal.sequence(), sequence);
        assert_eq!(window_redraw_requests(), requests);
        assert_eq!(pane.output_generation.load(Ordering::Acquire), view.output_generation);
        signal.reader_released(|_| panic!("no retry after receipt drainage"));
    }
}

/// A held exit follows worker handover. Even a pending display request cannot consume the
/// status line's generation or clear a queued output event before its acknowledgement.
#[test]
fn held_exit_recaptures_after_handoff_and_retirement_drops_the_commit() {
    let mut app = app();
    let id = app.__test_seed_tab("held");
    let pane = app.registry.pane_mut(id).unwrap();
    let before = pane.display_view().unwrap().clone();
    let producer = pane.view_producer.try_recv().unwrap();
    // The worker can disconnect while synchronized output is still open. Its future deadline
    // cannot prevent publication of the held status line after custody returns to the UI.
    let state = {
        let mut parser = pane.parser.lock();
        parser.advance(b"\x1b[?2026hheld");
        parser.synchronized_output()
    };
    pane.sync_deadline_word.store(
        crate::app::spawn_pane::pack_sync_deadline(
            state.epoch,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
        ),
        Ordering::Relaxed,
    );
    pane.sync_word.store(crate::app::spawn_pane::sync_word_of(state), Ordering::Release);
    pane.output_outstanding.store(true, Ordering::Release);
    pane.display_changed();
    pane.adopt_display_view();
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), &before));
    pane.return_producer.try_send(producer).unwrap();
    app.handle_pane_process_exited(id, PaneExitStatus::Code(1));
    let pane = app.registry.pane(id).unwrap();
    let held = pane.display_view().unwrap();
    assert_eq!(held.output_generation, before.output_generation + 1);
    assert!(held.payload.grid.revision() > before.payload.grid.revision());
    assert!(pane.output_outstanding.load(Ordering::Acquire));
    let witness = Arc::downgrade(held);
    assert!(app.__test_detach_main_pane(id));
    assert!(witness.upgrade().is_none());
}

/// Both report kinds rewrite a workerless parser without a PTY flush or a viewport change.
#[test]
fn report_rewrites_publish_complete_replacements_at_the_same_generation() {
    let mut app = app();
    app.__test_seed_tab("main");
    let report = app.__test_open_memory_report_window();
    let about = app.__test_open_about_window();
    for window in [report, about] {
        let id = app.__test_child_active_pane(window).unwrap();
        assert!(app.feed_report_pane(window, "first"));
        let first = app.registry.pane(id).unwrap().display_view().unwrap().clone();
        assert!(app.feed_report_pane(window, "other"));
        let second = app.registry.pane(id).unwrap().display_view().unwrap();
        assert_eq!(first.payload.grid.row_at_abs(0).unwrap()[0].ch, 'f');
        assert_eq!(second.payload.grid.row_at_abs(0).unwrap()[0].ch, 'o');
        assert!(second.serial > first.serial);
        assert_eq!(second.output_generation, first.output_generation);
    }
}

/// Releasing display demand must discard an unconsumed replacement as well as the last commit.
/// The old generation stays outstanding until the owning output event acknowledges it.
#[test]
fn visibility_releases_ready_and_committed_without_spending_output_credit() {
    let mut app = app();
    let id = app.__test_seed_tab("main");
    let pane = app.registry.pane_mut(id).unwrap();
    let committed = Arc::downgrade(pane.display_view().unwrap());
    pane.output_outstanding.store(true, Ordering::Release);
    crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(pane.service_local_view());
    assert!(pane.publication.has_ready());
    app.hide_main_window();
    let hidden = app.registry.pane(id).unwrap();
    assert!(hidden.display_view().is_none());
    assert!(!hidden.publication.has_ready());
    assert!(committed.upgrade().is_none());
    assert!(hidden.output_outstanding.load(Ordering::Acquire));
    app.show_main_window();
    let shown = app.registry.pane(id).unwrap();
    assert_eq!(shown.display_view().unwrap().output_generation, 1);
    assert!(shown.output_outstanding.load(Ordering::Acquire));
    assert_eq!(shown.observed_output_generation, 0);
    let owner = app.registry.main_window_id.unwrap();
    app.handle_window_occlusion(owner, true);
    assert!(app.registry.pane(id).unwrap().display_view().is_none());
    app.handle_window_occlusion(owner, false);
    assert_eq!(app.registry.pane(id).unwrap().display_view().unwrap().output_generation, 1);
}

/// No parser or image lock can be required to retain the old projection while a worker owns
/// publication. The real demand channel coalesces writes and returns credit after adoption.
#[test]
fn worker_demand_coalesces_and_local_service_cannot_steal_it() {
    let mut app = app();
    let id = app.__test_seed_tab("main");
    let pane = app.registry.pane_mut(id).unwrap();
    let before = pane.display_view().unwrap().clone();
    let producer = pane.view_producer.try_recv().unwrap();
    let _ = producer.wakeups().try_recv();
    let parser = pane.parser.clone();
    let images = pane.inline_images.clone();
    let busy = parser.lock();
    let writing = images.lock();
    for _ in 0..3 {
        pane.display_changed();
        assert!(!pane.adopt_display_view());
    }
    assert_eq!(producer.wakeups().len(), 1);
    assert!(Arc::ptr_eq(pane.display_view().unwrap(), &before));
    drop(writing);
    drop(busy);
    pane.return_producer.try_send(producer).unwrap();
    assert!(pane.adopt_display_view());
    let after = pane.display_view().unwrap();
    assert!(after.serial > before.serial);
    assert_eq!(after.output_generation, before.output_generation);
    let producer = pane.view_producer.try_recv().unwrap();
    assert_eq!(producer.wakeups().len(), 1, "acceptance returned the build credit");
    pane.return_producer.try_send(producer).unwrap();
}

/// A local redraw cannot make an open synchronized update visible. Its reset permits capture
/// without spending a presentation credit in the pane lifecycle.
#[test]
fn local_mutation_waits_for_synchronized_output_reset() {
    let mut app = app();
    let id = app.__test_seed_tab("main");
    let before = app.registry.pane(id).unwrap().display_view().unwrap().clone();
    assert!(app.__test_advance_pane_parser(id, b"\x1b[?2026hpartial"));
    let pane = app.registry.pane_mut(id).unwrap();
    pane.adopt_display_view();
    assert!(Arc::ptr_eq(&before, pane.display_view().unwrap()));
    assert!(app.__test_advance_pane_parser(id, b" done\x1b[?2026l"));
    let pane = app.registry.pane_mut(id).unwrap();
    pane.adopt_display_view();
    let complete = pane.display_view().unwrap();
    assert!(!complete.payload.facts.synchronized_output().set);
    assert_eq!(complete.payload.grid.row_at_abs(0).unwrap()[8].ch, 'd');
    assert_eq!(pane.presented_sync_resets, 0);
}

/// A theme change affects a quiet pane even when no renderer is attached. It must not revive
/// inactive panes, spend output credit or require the next PTY byte to refresh the projection.
#[test]
fn theme_changes_republish_only_the_shown_tab() {
    let mut app = app();
    let inactive = app.__test_seed_tab("background");
    let active = app.__test_seed_tab("foreground");
    let before = app.registry.pane(active).unwrap().display_view().unwrap().clone();
    app.install_theme(Theme::default(), "test");
    let after = app.registry.pane(active).unwrap().display_view().unwrap();
    assert!(after.serial > before.serial);
    assert!(after.key().style_epoch > before.key().style_epoch);
    assert_eq!(after.output_generation, before.output_generation);
    assert!(app.registry.pane(inactive).unwrap().display_view().is_none());
}

/// Replacing a pane under the same numeric id must renew ownership and release the old view.
#[test]
fn same_id_replacement_cannot_reuse_the_old_display_key() {
    let mut app = app();
    let id = app.__test_seed_tab("source");
    let window = app.main_mut().unwrap();
    let original = window.panes[&id].display_view().unwrap();
    let key = original.key();
    let witness = Arc::downgrade(original);
    let replacement = PaneState::new(Arc::new(Mutex::new(Parser::new(Grid::new(80, 24)))), None);
    let old = window.panes.insert_for_test(id, replacement).unwrap();
    window.reconcile_display_views();
    assert!(old.display_view().is_none());
    assert!(witness.upgrade().is_none());
    let current = window.panes[&id].display_view().unwrap();
    assert_ne!(key.owner_epoch, current.key().owner_epoch);
}

/// Even a replacement already queued by the sole producer must disappear at the pane-map
/// boundary, before either a destination or the reaper takes custody of the detached pane.
#[test]
fn detach_retracts_a_ready_publication_before_any_new_owner_exists() {
    use crate::app::pane_publication::ViewKey;
    let mut app = app();
    let id = app.__test_seed_tab("moving");
    let window = app.main_mut().unwrap();
    let pane = window.panes.get_mut(&id).unwrap();
    let requested = ViewKey { layout_epoch: 13, style_epoch: 7, ..pane.display_key() };
    pane.request_view(requested);
    assert!(pane.service_local_view());
    assert!(pane.publication.has_ready());
    let mut detached = window.remove_pane(id).unwrap();
    let ready = detached.pane().publication.has_ready();
    let accepted = detached.pane_mut().take_ready_view(requested);
    app.retire_pane(detached);
    assert!(!ready);
    assert!(accepted.is_none());
}

/// Idle trimming must free the evicted list even when a reader keeps the committed text.
/// Private charges model independent stores; sharing the backing bytes bounds fixture memory.
#[test]
fn idle_media_eviction_refreshes_the_visible_owner_without_new_output() {
    use crate::app::media::{self, InlineMediaPool};
    let pool = InlineMediaPool::new();
    let mut app = app().with_inline_media_pool(pool.clone());
    let id = app.__test_seed_tab("images");
    let pixels: Arc<[u8]> = vec![0; media::MIN_PANE_INLINE_MEDIA_BYTES].into();
    let fill = |pane: &PaneState, count: u64| {
        let mut store = pane.inline_images.lock();
        for image in 1..=count {
            store.push(sonicterm_render_model::InlineImage {
                id: image,
                row: 0,
                col: 0,
                scroll_mark: 0,
                width: 1024,
                height: 1024,
                bgra: pixels.clone(),
                kitty: None,
            });
        }
        let removed = media::trim_inline_images_charged(&mut store, &pane.inline_media_charge);
        drop(store);
        assert!(removed.is_empty());
    };
    let pane = app.registry.pane_mut(id).unwrap();
    fill(pane, 2);
    pane.display_changed();
    pane.adopt_display_view();
    let before = Arc::clone(pane.display_view().unwrap());
    let images = pane.inline_images.try_snapshot().unwrap();
    assert_eq!(images.len(), 2);
    let witness = Arc::downgrade(&images.images);
    let revision = images.revision;
    drop(images);
    let mut crowd = Vec::new();
    for _ in 0..media::MAX_PROCESS_INLINE_MEDIA_BYTES / pixels.len() {
        if pool.bytes() > media::MAX_PROCESS_INLINE_MEDIA_BYTES {
            break;
        }
        let peer = PaneState::new_with_media_pool(
            Arc::new(Mutex::new(Parser::new(Grid::new(8, 2)))),
            None,
            &pool,
        );
        fill(&peer, 1);
        crowd.push(peer);
    }
    assert!(pool.bytes() > media::MAX_PROCESS_INLINE_MEDIA_BYTES);
    let _ = app.__test_sample_pane_retention_now();
    let pane = app.registry.pane(id).unwrap();
    let after = pane.inline_images.try_snapshot().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, 2);
    assert_ne!(after.revision, revision);
    assert_eq!(pane.display_view().unwrap().output_generation, before.output_generation);
    assert!(witness.upgrade().is_none());
}

/// The sole local capture guard checks synchronization itself, so an asynchronous rearm cannot
/// expose a prefix and the exit line can still be frozen after the worker hands back custody.
#[test]
fn local_service_checks_sync_under_the_capture_guard_except_on_exit() {
    let mut pane = PaneState::new(Arc::new(Mutex::new(Parser::new(Grid::new(40, 4)))), None);
    pane.activate_display();
    let mut key = pane.display_view().unwrap().key();
    key.style_epoch += 1;
    pane.parser.lock().advance(b"\x1b[?2026hheld");
    pane.request_view(key);
    assert!(!pane.service_local_view());
    assert!(!pane.publication.has_ready());
    pane.exit_reported = true;
    assert!(pane.service_local_view());
    let complete = pane.take_ready_view(key).unwrap();
    assert_eq!(complete.payload.grid.row_at_abs(0).unwrap()[0].ch, 'h');
}

/// An agent may install a pane that already has a seed in an inactive tab. The registration
/// path must revoke that demand even though no visible topology resize follows the install.
#[test]
fn owner_registration_releases_a_seed_inserted_into_a_background_tab() {
    check_background_seed(true);
}

/// Accounting can be unavailable without making an inactive tab visible.
#[test]
fn unregistered_window_releases_a_background_seed() {
    check_background_seed(false);
}

fn check_background_seed(registered: bool) {
    use crate::app::{next_pane_id, PaneTree, Tab, TabState};
    let mut app = app();
    let current = app.__test_seed_tab("shown");
    let mut pane = PaneState::new(Arc::new(Mutex::new(Parser::new(Grid::new(80, 24)))), None);
    pane.activate_display();
    let witness = Arc::downgrade(pane.display_view().unwrap());
    let id = next_pane_id();
    let window = app.main_mut().unwrap();
    window.tabs.insert_inactive(1, Tab::new("background"));
    window.tab_states.push(TabState::new(PaneTree::leaf(id), id));
    window.panes.attach_new(id, pane);
    let guard = (!registered).then(|| window.owner.take().unwrap());
    app.reconcile_pane_owners();
    if let Some(guard) = guard {
        app.main_mut().unwrap().owner = Some(guard);
        assert!(app.registry.pane(id).unwrap().owner.is_none());
    }
    assert!(witness.upgrade().is_none());
    assert!(app.registry.pane(current).unwrap().display_view().is_some());
    assert!(app.registry.pane(id).unwrap().display_view().is_none());
}

/// Install the fixture's idle native handle through the production constructor. The fixture
/// retains teardown custody and no VT worker has yet removed the sole producer.
#[cfg(any(windows, unix))]
#[test]
fn native_pty_seed_names_the_incarnation_before_worker_start() {
    if crate::app::pty_test_support::isolated() {
        return;
    }
    let (mut app, _, id) = crate::app::mod_tests::input_test_app();
    let pane = app.registry.pane_mut(id).unwrap();
    let pty = pane.pty.take().unwrap();
    let incarnation = pty.incarnation();
    *pane = PaneState::new(pane.parser.clone(), Some(pty));
    assert_ne!(incarnation, 0);
    let seed = pane.display_view().unwrap();
    assert_eq!(seed.key().incarnation, incarnation);
    assert_eq!(seed.output_generation, 0);
    assert_eq!(pane.view_producer.len(), 1);
    assert!(!pane.publication.has_ready());
}

/// A queued wake can outlive visibility. Acknowledging it must not recreate demand, and a
/// subsequent hidden flush must remain outstanding through adoption of the newest generation.
#[test]
fn hidden_output_and_a_stale_wake_do_not_revive_or_acknowledge_the_view() {
    use crate::app::output_event::OutputEvent;
    let mut app = app();
    let pane_id = app.__test_seed_tab("hidden");
    let window_id = app.registry.main_window_id.unwrap();
    assert_eq!(app.__test_publish_pane_output(window_id, pane_id, b"a"), [window_id]);
    app.hide_main_window();
    assert!(app.__test_publish_pane_output(window_id, pane_id, b"b").is_empty());
    app.service_output_event(OutputEvent::Pane { window_id, pane_id }, std::time::Instant::now());
    let pane = app.registry.pane_mut(pane_id).unwrap();
    assert!(!pane.output_outstanding.load(Ordering::Acquire));
    assert!(!pane.service_local_view());
    assert!(!pane.adopt_display_view());
    assert!(pane.display_view().is_none());
    assert_eq!(app.__test_publish_pane_output(window_id, pane_id, b"c"), [window_id]);
    app.show_main_window();
    let pane = app.registry.pane(pane_id).unwrap();
    let view = pane.display_view().unwrap();
    assert_eq!(view.output_generation, 3);
    assert_eq!(view.payload.grid.row_at_abs(0).unwrap()[2].ch, 'c');
    assert_eq!(pane.observed_output_generation, 0);
    assert!(pane.output_outstanding.load(Ordering::Acquire));
}

/// Unlike a temporarily hidden binding, retirement refuses both new demand and late credit.
#[test]
fn retirement_cannot_be_reversed_by_activation_or_output() {
    let mut pane = PaneState::new(Arc::new(Mutex::new(Parser::new(Grid::new(20, 3)))), None);
    pane.activate_display();
    assert!(pane.display_view().is_some());
    pane.retire_display();
    pane.activate_display();
    crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
    assert!(!pane.service_local_view());
    assert!(!pane.adopt_display_view());
    assert!(pane.display_view().is_none());
    assert!(!pane.publication.has_ready());
}

/// Fill the history exactly so every subsequent scroll evicts one row.
fn pin_history(pane: &mut PaneState, limit: usize, top: u64) {
    {
        let mut parser = pane.parser.lock();
        parser.grid_mut().set_scrollback_limit(limit);
        for _ in 0..limit {
            parser.grid_mut().scroll_up(1);
        }
        assert_eq!(parser.grid().scrollback_len(), limit);
    }
    pane.pin_viewport_top(Some(top));
}

/// Publish through the sole endpoint, then keep it out of UI custody during adoption so
/// a replacement discarded by a spurious request cannot be rebuilt in the same call.
#[test]
fn consecutive_evictions_keep_the_original_demand_and_return_each_credit() {
    let mut app = app();
    let id = app.__test_seed_tab("pinned");
    let pane = app.registry.pane_mut(id).unwrap();
    pin_history(pane, 20, 10);
    let key = pane.display_view().unwrap().key();
    assert_eq!(pane.viewport_top_abs, Some(10));
    for (generation, expected) in [(1, 5), (2, 0), (3, 0)] {
        for _ in 0..5 {
            pane.parser.lock().grid_mut().scroll_up(1);
        }
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.service_local_view());
        let producer = pane.view_producer.try_recv().unwrap();
        assert!(pane.publication.has_ready());
        assert!(pane.adopt_display_view(), "lost generation {generation} at {expected}");
        let view = pane.display_view().unwrap();
        assert_eq!(view.key(), key);
        assert_eq!(view.output_generation, generation);
        assert_eq!(view.payload.viewport_top_abs, Some(expected));
        assert_eq!(pane.viewport_top_abs, Some(expected));
        // No intervening UI wake may rewrite the demand between the two eviction batches.
        assert_eq!(producer.wakeups().len(), 1);
        pane.return_producer.try_send(producer).unwrap();
    }
    assert!(!pane.adopt_display_view());
}

/// Clearing pinned history returns the display to the live tail. The producer must use that
/// accepted baseline when history starts growing again, even without a new viewport write.
#[test]
fn cleared_pin_follows_new_output_instead_of_replaying_the_original_request() {
    let mut app = app();
    let id = app.__test_seed_tab("clear history");
    let pane = app.registry.pane_mut(id).unwrap();
    pin_history(pane, 20, 10);
    let key = pane.display_key();
    assert_eq!(pane.viewport_top_abs, Some(10));
    for generation in [1, 2] {
        {
            let mut parser = pane.parser.lock();
            if generation == 1 {
                parser.grid_mut().clear_scrollback();
            } else {
                parser.grid_mut().scroll_up(1);
            }
            assert_eq!(parser.grid().scrollback_evicted(), 20);
            assert_eq!(parser.grid().scrollback_len() as u64, generation - 1);
        }
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.service_local_view());
        // Take custody away from the UI so it cannot silently rebuild the worker's publication.
        let producer = pane.view_producer.try_recv().unwrap();
        assert!(pane.adopt_display_view());
        let view = pane.display_view().unwrap();
        assert_eq!(view.key(), key);
        assert_eq!(view.output_generation, generation);
        assert_eq!(pane.viewport_top_abs, None, "generation {generation}");
        assert_eq!(view.payload.viewport_top_abs, None);
        assert_eq!(view.payload.grid.view_top_abs(), generation - 1);
        pane.return_producer.try_send(producer).unwrap();
    }
}

/// Repinning the original number after a rebase is a new request, even for compatibility
/// field assignments. Neither kind of UI write can accept the queued projection of row zero.
#[test]
fn repinning_after_eviction_supersedes_the_ready_view() {
    for direct in [false, true] {
        let mut app = app();
        let id = app.__test_seed_tab("repin");
        let pane = app.registry.pane_mut(id).unwrap();
        pin_history(pane, 20, 10);
        for expected in [5, 0] {
            for _ in 0..5 {
                pane.parser.lock().grid_mut().scroll_up(1);
            }
            crate::app::spawn_pane::publish_grid_change(
                &pane.output_generation,
                &pane.change_signal,
            );
            assert!(pane.service_local_view());
            if expected == 5 {
                assert!(pane.adopt_display_view());
            }
        }
        let before = pane.display_view().unwrap().clone();
        assert_eq!(before.payload.viewport_top_abs, Some(5));
        let producer = pane.view_producer.try_recv().unwrap();
        if direct {
            pane.viewport_top_abs = Some(10);
        } else {
            pane.pin_viewport_top(Some(10));
        }
        assert!(!pane.adopt_display_view(), "stale replacement, direct={direct}");
        assert!(!pane.publication.has_ready());
        assert!(Arc::ptr_eq(&before, pane.display_view().unwrap()));
        pane.return_producer.try_send(producer).unwrap();
        assert!(pane.adopt_display_view());
        assert_eq!(pane.display_view().unwrap().payload.viewport_top_abs, Some(10));
        assert!(pane.viewport_anchor.write_generation() > before.key().viewport_write);
        // A successful adoption is immediately drawable. Settling a compatibility assignment
        // cannot require a second capture of the same output to correct its write generation.
        assert_eq!(pane.display_view().unwrap().key(), pane.display_key(), "direct={direct}");
        assert!(!pane.service_local_view(), "duplicate publication, direct={direct}");
        // New output must advance the accepted pin, not reinterpret the same external field
        // assignment at every new eviction baseline.
        pane.parser.lock().grid_mut().scroll_up(1);
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.service_local_view());
        let producer = pane.view_producer.try_recv().unwrap();
        assert!(pane.adopt_display_view());
        assert_eq!(pane.viewport_top_abs, Some(9), "direct={direct}");
        pane.return_producer.try_send(producer).unwrap();
    }
}

/// A raw pin resolved on the primary screen suspends on alternate entry. Its original
/// write must not be replayed against the alternate grid or a later primary baseline.
#[test]
fn compatibility_pin_suspends_and_resumes_on_the_same_demand() {
    let mut app = app();
    let id = app.__test_seed_tab("alternate");
    let pane = app.registry.pane_mut(id).unwrap();
    pin_history(pane, 20, 3);
    pane.viewport_top_abs = Some(10);
    let producer = pane.view_producer.try_recv().unwrap();
    assert!(!pane.adopt_display_view());
    let demand = pane.publication.requested_view().unwrap();
    pane.return_producer.try_send(producer).unwrap();
    assert!(pane.adopt_display_view());
    assert!(demand.ptr_eq(&pane.publication.requested_view().unwrap()));
    let key = pane.display_key();
    for (enter, expected) in [(true, None), (false, Some(8))] {
        {
            let mut parser = pane.parser.lock();
            if enter {
                parser.advance(b"\x1b[?1049h");
            } else {
                parser.advance(b"\x1b[?1049l");
                parser.grid_mut().scroll_up(1);
                parser.grid_mut().scroll_up(1);
            }
        }
        crate::app::spawn_pane::publish_grid_change(&pane.output_generation, &pane.change_signal);
        assert!(pane.adopt_display_view());
        let view = pane.display_view().unwrap();
        assert_eq!(view.payload.grid.is_alt(), enter);
        assert_eq!(view.payload.viewport_top_abs, expected);
        assert_eq!(view.key(), key);
        assert!(demand.ptr_eq(&pane.publication.requested_view().unwrap()));
    }
}

/// Rollback restores membership, not eligibility from the instant before detachment.
#[test]
fn rollback_obeys_current_hidden_and_occluded_state() {
    for hidden in [true, false] {
        let mut app = app();
        let id = app.__test_seed_tab("moving");
        let owner = app.registry.main_window_id.unwrap();
        let detached = app.detach_for_tear_out(TearOutSource::Main(owner), 0).unwrap();
        if hidden {
            app.hide_main_window();
        } else {
            app.handle_window_occlusion(owner, true);
        }
        app.rollback_detached_tab(detached);
        let pane = app.registry.pane_mut(id).unwrap();
        assert!(pane.display_view().is_none(), "hidden={hidden}");
        assert!(!pane.service_local_view());
        if hidden {
            app.show_main_window();
        } else {
            app.handle_window_occlusion(owner, false);
        }
        assert!(app.registry.pane(id).unwrap().display_view().is_some());
    }
}

/// The acknowledged OS route removes the active tab without an in-process destination resize.
#[test]
fn accepted_os_handoff_reactivates_the_surviving_tab() {
    let mut app = app();
    let survivor = app.__test_seed_tab("stay");
    let moving = app.__test_seed_tab("move");
    assert!(app.registry.pane(survivor).unwrap().display_view().is_none());
    app.__test_set_os_drag_sink(Arc::new(crate::app::mod_tests::RetiringSink));
    assert!(app.try_os_drag_handoff(1));
    assert!(app.registry.pane(moving).is_none());
    assert!(app.registry.pane(survivor).unwrap().display_view().is_some());
}

/// An uncontended drag must commit after dropping the parser guard; release has no later
/// output event or pending motion to repair a missed projection.
#[test]
fn idle_thumb_release_leaves_the_last_motion_committed() {
    use crate::app::scrollbar_input::{ScrollbarDragState, ThumbBinding};
    use sonicterm_cfg::config::ScrollbarMode;
    use sonicterm_ui::scrollbar::{Point, Rect, ScrollbarGeometry};
    use std::time::Instant;
    let mut app = app();
    let pane_id = app.__test_seed_tab("thumb");
    let window = app.main_mut().unwrap();
    let pane = window.panes.get_mut(&pane_id).unwrap();
    pin_history(pane, 100, 10);
    let before = pane.display_view().unwrap().clone();
    let binding =
        ThumbBinding::capture(window, pane_id, window.panes[&pane_id].parser.lock().grid());
    let drag = ScrollbarDragState {
        pane_id,
        geometry: ScrollbarGeometry {
            track_rect: Rect::new(190., 0., 8., 120.),
            thumb_rect: Rect::new(190., 100., 8., 20.),
        },
        press_y: 100.,
        grab_offset: 0.,
        viewport_rows: 24,
        total_rows: 124,
    };
    window.mouse_down = true;
    window.begin_scrollbar_drag(drag, ScrollbarMode::Auto, Instant::now());
    window.thumb_binding = binding;
    assert!(window.move_thumb(Point::new(191., 40.), ScrollbarMode::Auto));
    assert!(window.end_scrollbar_drag(ScrollbarMode::Auto, Instant::now()));
    assert!(window.thumb_binding.is_none());
    let view = window.panes[&pane_id].display_view().unwrap();
    assert_eq!(view.payload.viewport_top_abs, Some(40));
    assert_eq!(view.payload.grid.view_top_abs(), 40);
    assert!(view.key().viewport_write > before.key().viewport_write);
    assert_eq!(view.output_generation, before.output_generation);
}

/// A lower cap rebases both anchors, but only the shown tab should consume a publication.
#[test]
fn scrollback_reload_refreshes_only_the_visible_tab_until_activation() {
    let mut app = app();
    let child = app.__test_seed_child_window(&["idle", "shown"]);
    let idle = app.registry.windows[&child].tab_states[0].active_pane;
    let shown = app.__test_child_active_pane(child).unwrap();
    for id in [idle, shown] {
        pin_history(app.registry.pane_mut(id).unwrap(), 10, 8);
    }
    let before = app.registry.pane(shown).unwrap().display_view().unwrap().clone();
    assert_eq!(before.payload.viewport_top_abs, Some(8));
    let mut config = app.config.clone();
    config.terminal.scrollback = 4;
    app.apply_new_config(config);
    let after = app.registry.pane(shown).unwrap().display_view().unwrap();
    assert_eq!(after.payload.viewport_top_abs, Some(2));
    assert_eq!(after.output_generation, before.output_generation);
    assert!(after.serial > before.serial);
    let background = app.registry.pane_mut(idle).unwrap();
    assert_eq!(background.viewport_top_abs, Some(2));
    assert!(background.display_view().is_none());
    assert!(!background.service_local_view());
    assert!(app.__test_invoke_activate_tab_in_child(child, 0));
    let activated = app.registry.pane(idle).unwrap().display_view().unwrap();
    assert_eq!(activated.payload.viewport_top_abs, Some(2));
    assert_eq!(activated.output_generation, 0);
    assert!(app.registry.pane(shown).unwrap().display_view().is_none());
}
