//! Visible layout and active-pane identity validation.

use super::super::visible_frame_tests::*;
use super::*;

thread_local! {
    // Count id validation separately from the lookups that lend fresh live handles.
    static EXISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// In the test binary only, count the two operations normally reached through PaneMap's
// Deref. Delegate to the same backing map; a missing pane must still fail real validation.
impl crate::app::PaneMap {
    pub(in crate::app) fn contains_key(&self, id: &u64) -> bool {
        EXISTS.set(EXISTS.get() + 1);
        HashMap::contains_key(self, id)
    }

    pub(in crate::app) fn get(&self, id: &u64) -> Option<&crate::app::PaneState> {
        LOOKUPS.set(LOOKUPS.get() + 1);
        HashMap::get(self, id)
    }
}

/// A debug hit independently validates every leaf in the fresh-layout oracle. Charge those
/// probes only to the oracle, never to the membership check under test.
fn capture_probes(
    app: &mut App,
    owner: WindowId,
    child: bool,
    leaves: usize,
) -> (VisibleFrameSources, usize) {
    use crate::app::tab_tree::HITS;
    let hits = HITS.get();
    EXISTS.set(0);
    LOOKUPS.set(0);
    let frame = sources(app, owner, child).unwrap();
    let oracle = if cfg!(debug_assertions) { (HITS.get() - hits) * leaves } else { 0 };
    assert_eq!(LOOKUPS.get(), frame.entries.len(), "one fresh lookup per visible handle");
    (frame, EXISTS.get().checked_sub(oracle).expect("debug oracle visits every leaf"))
}

/// Small headless panes keep a large hidden-tab fixture independent of native PTYs and media.
fn layout_pane(app: &App) -> crate::app::PaneState {
    let parser =
        Parser::new_with_staging_pool(Grid::new(8, 3), None, Arc::clone(&app.capture_staging_pool));
    crate::app::PaneState::new_with_media_pool(
        Arc::new(Mutex::new(parser)),
        None,
        &app.inline_media_pool,
    )
}

/// A stable hit needs no membership walk. Changing even an inactive member costs one
/// active-tree validation, not a walk of all hidden tabs, and establishes the next proof.
#[test]
fn layout_membership_probes_only_on_change_in_both_roles() {
    let mut readings = Vec::new();
    for child in [false, true] {
        for visible in [1, 4, 32] {
            let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
            app.__test_seed_tab("main");
            let owner = if child {
                app.__test_seed_child_window(&["child"])
            } else {
                app.registry.main_window_id.unwrap()
            };
            let mut ids = vec![app.registry.windows[&owner].tab_states[0].active_pane];
            for index in 1..visible + 100 {
                let id = next_pane_id();
                let pane = layout_pane(&app);
                let window = app.registry.windows.get_mut(&owner).unwrap();
                window.panes.attach_new(id, pane);
                if index < visible {
                    assert!(window.tab_states[0].tree.split(ids[index / 2], Direction::Right, id));
                    ids.push(id);
                } else {
                    window
                        .tabs
                        .insert_inactive(window.tab_states.len(), crate::app::Tab::new("hidden"));
                    window.tab_states.push(TabState::new(PaneTree::leaf(id), id));
                }
            }
            let state = &app.registry.windows[&owner];
            assert_eq!((state.tabs.len(), state.panes.len()), (101, visible + 100));
            let hidden = state.tab_states[100].active_pane;
            let (cold, checks) = capture_probes(&mut app, owner, child, visible);
            assert_eq!((cold.entries.len(), checks), (visible, visible));
            let mut warm = [0; 3];
            for count in &mut warm {
                let (frame, checks) = capture_probes(&mut app, owner, child, visible);
                assert!(frame.scrollbar_rects().eq(cold.scrollbar_rects()));
                *count = checks;
            }
            let panes = &mut app.registry.windows.get_mut(&owner).unwrap().panes;
            let detached = panes.detach(hidden).unwrap();
            assert!(panes.attach(detached).is_ok());
            let (_, changed) = capture_probes(&mut app, owner, child, visible);
            let (_, repeated) = capture_probes(&mut app, owner, child, visible);
            readings.push((child, visible, warm, changed, repeated));
        }
    }
    assert!(
        readings.iter().all(|&(_, visible, warm, changed, repeated)| {
            warm == [0; 3] && changed == visible && repeated == 0
        }),
        "(child, visible, warm, changed, repeated): {readings:?}"
    );
}

/// A different map in the same window can have the same cardinality and visible pane but
/// lack the zoom-hidden leaf. A failed validation must never certify that map for a retry.
#[test]
fn layout_membership_rejects_foreign_and_missing_zoom_hidden_panes() {
    use crate::app::PaneMap;
    for child in [false, true] {
        let (mut app, owner, hidden, active, inactive) = fixture(child, true);
        let (initial, checks) = capture_probes(&mut app, owner, child, 2);
        assert_eq!((initial.active_id(), checks), (active, 2));
        let foreign = PaneMap::founding(HashMap::from([
            (active, layout_pane(&app)),
            (inactive, layout_pane(&app)),
            (next_pane_id(), layout_pane(&app)),
        ]));
        let window = app.registry.windows.get_mut(&owner).unwrap();
        assert_eq!(window.panes.len(), foreign.len());
        let original = std::mem::replace(&mut window.panes, foreign);
        let missing = FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingPane(hidden));
        for _ in 0..2 {
            LOOKUPS.set(0);
            assert_eq!(sources(&mut app, owner, child).err(), Some(missing));
            assert_eq!(LOOKUPS.get(), 0, "no visible handle before complete validation");
        }
        let window = app.registry.windows.get_mut(&owner).unwrap();
        window.panes = original;
        assert_eq!(sources(&mut app, owner, child).unwrap().active_id(), active);
        let panes = &mut app.registry.windows.get_mut(&owner).unwrap().panes;
        let removed = panes.remove_for_test(&hidden).unwrap();
        assert_eq!(sources(&mut app, owner, child).err(), Some(missing));
        let panes = &mut app.registry.windows.get_mut(&owner).unwrap().panes;
        assert!(panes.insert_for_test(hidden, removed).is_none());
        assert_eq!(capture_probes(&mut app, owner, child, 2).1, 2);
        assert_eq!(capture_probes(&mut app, owner, child, 2).1, 0);
    }
}

/// The proof covers IDs only. Every capture must read the current viewport and live parser
/// and image handles, even if a same-ID replacement leaves the tree and geometry unchanged.
#[test]
fn layout_membership_keeps_live_handles_and_viewport_fresh() {
    for child in [false, true] {
        let (mut app, owner, _, active, _) = fixture(child, false);
        let pane = &app.registry.windows[&owner].panes[&active];
        let parser_refs = Arc::strong_count(&pane.parser);
        let image_refs = Arc::strong_count(&pane.inline_images);
        let (first, _) = capture_probes(&mut app, owner, child, 2);
        let pane = app.registry.windows.get_mut(&owner).unwrap().panes.get_mut(&active).unwrap();
        pane.parser.lock().advance(b"old\r\nline\r\nnext\r\nlast");
        pane.pin_viewport_top(Some(0));
        let (second, checks) = capture_probes(&mut app, owner, child, 2);
        let entry = &second.entries[second.active_pos];
        assert_eq!(checks, 0);
        assert_eq!(entry.viewport_top_abs, Some(0));
        assert_eq!(
            entry.viewport_anchor.write_generation(),
            app.registry.windows[&owner].panes[&active].viewport_anchor.write_generation()
        );
        assert_eq!(entry.parser.lock().grid().scrollback_len(), 1);
        assert_eq!(first.entries[first.active_pos].viewport_top_abs, None);
        drop((first, second));
        // The cache stays warm but must not retain any parser or media handle of its own.
        let pane = &app.registry.windows[&owner].panes[&active];
        assert_eq!(Arc::strong_count(&pane.parser), parser_refs);
        assert_eq!(Arc::strong_count(&pane.inline_images), image_refs);
        let replacement = layout_pane(&app);
        replacement.parser.lock().advance(b"new");
        let window = app.registry.windows.get_mut(&owner).unwrap();
        let old = window.panes.insert_for_test(active, replacement).unwrap();
        let (current, checks) = capture_probes(&mut app, owner, child, 2);
        assert_eq!(checks, 2);
        let entry = &current.entries[current.active_pos];
        let live = &app.registry.windows[&owner].panes[&active];
        assert!(Arc::ptr_eq(&entry.parser, &live.parser));
        assert!(Arc::ptr_eq(&entry.images, &live.inline_images));
        assert!(!Arc::ptr_eq(&entry.parser, &old.parser));
        assert!(!Arc::ptr_eq(&entry.images, &old.inline_images));
        assert_eq!(entry.viewport_top_abs, None);
        assert_eq!(entry.parser.lock().grid().row(0)[0].ch, 'n');
        assert_eq!(capture_probes(&mut app, owner, child, 2).1, 0);
    }
}

/// A real transfer moves the warm tree without changing its geometry. Destination membership
/// must still be validated once, including the hidden sibling, before lending the layout again.
#[test]
fn layout_membership_revalidates_a_transferred_tab_at_identical_geometry() {
    let (mut app, main, _, active, _) = fixture(false, true);
    let child = app.__test_seed_child_window(&["destination"]);
    let outer = Rect::new(0.0, 0.0, 400.0, 120.0);
    assert!(app.__test_set_child_pane_viewport(child, outer, 10.0, 20.0));
    let (before, _) = capture_probes(&mut app, main, false, 2);
    assert_eq!(capture_probes(&mut app, main, false, 2).1, 0);
    app.transfer_tab(None, 0, Some(child), 1).expect("transfer to child");
    let (moved, checks) = capture_probes(&mut app, child, true, 2);
    assert_eq!((moved.tab_index, moved.active_id(), checks), (1, active, 2));
    assert!(moved.scrollbar_rects().eq(before.scrollbar_rects()));
    assert!(Arc::ptr_eq(&moved.entries[0].parser, &before.entries[0].parser));
    assert_eq!(capture_probes(&mut app, child, true, 2).1, 0);
}

/// Parser and media barriers in inactive tabs and zoom-hidden siblings never block either role.
#[test]
fn hidden_parser_and_image_barriers_do_not_block_visible_assembly_in_either_role() {
    for child in [false, true] {
        for zoom in [false, true] {
            for image_lock in [false, true] {
                let (mut app, window, left, right, inactive) = fixture(child, zoom);
                let hidden = if zoom { left } else { inactive };
                let parser = Arc::clone(&app.registry.windows[&window].panes[&hidden].parser);
                let images =
                    Arc::clone(&app.registry.windows[&window].panes[&hidden].inline_images);
                let ready = Arc::new(Barrier::new(2));
                let release = Arc::new(Barrier::new(2));
                let worker_ready = Arc::clone(&ready);
                let worker_release = Arc::clone(&release);
                let sources = sources(&mut app, window, child).ok().unwrap();
                let worker = std::thread::spawn(move || {
                    if image_lock {
                        let _held = images.lock();
                        worker_ready.wait();
                        worker_release.wait();
                    } else {
                        let _held = parser.lock();
                        worker_ready.wait();
                        worker_release.wait();
                    }
                });
                ready.wait();
                // Always release the worker even when the collector returns an error under mutation.
                let collected = sources.try_collect(|| {});
                release.wait();
                worker.join().unwrap();
                let mut held = collected.expect("hidden locks cannot defer the visible frame");
                let expected = if zoom { vec![right] } else { vec![left, right] };
                assert_eq!(*sources.image_visits.borrow(), expected);
                assert_eq!(
                    *sources.image_clones.borrow(),
                    expected.iter().map(|id| (*id, 1)).collect::<Vec<_>>()
                );
                let mut called = false;
                assemble(&mut app, window, &sources, &mut held, |panes| {
                    called = true;
                    assert_eq!(panes.iter().map(|pane| pane.id).collect::<Vec<_>>(), expected);
                    assert_eq!(
                        panes.iter().position(|pane| pane.is_active),
                        Some(sources.active_pos)
                    );
                    assert_eq!(panes[sources.active_pos].id, right);
                    for pane in panes {
                        assert_eq!(pane.inline_images.len(), 1);
                        assert!(app_free_try_lock_probe(&sources, pane.id).is_none());
                    }
                });
                assert!(called);
                assert!(
                    held.images.iter().all(|images| images.is_empty()),
                    "media snapshots were moved, not cloned twice"
                );
                assert_eq!(app.registry.windows[&window].retry_not_before, None);
            }
        }
    }
}

/// Production acquisition, except that the parser of `pane_id` is never waited for: its probe
/// fails and the wait gives up, so a contended pane is reported without spending the budget.
struct GiveUpOn {
    pane_id: u64,
}

impl ParserAcquire for GiveUpOn {
    fn now(&self) -> Instant {
        TimedParserAcquire.now()
    }

    fn probe<'a>(&self, pane_id: u64, parser: &'a Mutex<Parser>) -> Option<MutexGuard<'a, Parser>> {
        TimedParserAcquire.probe(pane_id, parser)
    }

    fn after_failed_probe(&self, _pane_id: u64) {}

    fn wait_until<'a>(
        &self,
        pane_id: u64,
        parser: &'a Mutex<Parser>,
        deadline: Instant,
    ) -> Option<MutexGuard<'a, Parser>> {
        if pane_id == self.pane_id {
            // When: pane_id is the held pane, waiting could only time out, so it gives up at once.
            return None;
        }
        TimedParserAcquire.wait_until(pane_id, parser, deadline)
    }
}

/// Any visible parser/media miss aborts the whole frame and releases earlier locks and media clones.
#[test]
fn visible_parser_and_image_barriers_release_everything_before_retry_in_either_role() {
    for child in [false, true] {
        for image_lock in [false, true] {
            for blocked_position in [0, 1] {
                let (mut app, window, left, right, _) = fixture(child, false);
                let blocked = [left, right][blocked_position];
                let source_counts: Vec<_> = [left, right]
                    .into_iter()
                    .map(|id| {
                        let pane = &app.registry.windows[&window].panes[&id];
                        (
                            id,
                            Arc::strong_count(&pane.parser),
                            Arc::strong_count(&pane.inline_images),
                        )
                    })
                    .collect();
                let parser = Arc::clone(&app.registry.windows[&window].panes[&blocked].parser);
                let images =
                    Arc::clone(&app.registry.windows[&window].panes[&blocked].inline_images);
                let pixel = Arc::clone(
                    &app.registry.windows[&window].panes[&left].inline_images.lock()[0].bgra,
                );
                let pixel_baseline = Arc::strong_count(&pixel);
                let ready = Arc::new(Barrier::new(2));
                let release = Arc::new(Barrier::new(2));
                let worker_ready = Arc::clone(&ready);
                let worker_release = Arc::clone(&release);
                let sources = sources(&mut app, window, child).ok().unwrap();
                let worker = std::thread::spawn(move || {
                    if image_lock {
                        let _held = images.lock();
                        worker_ready.wait();
                        worker_release.wait();
                    } else {
                        let _held = parser.lock();
                        worker_ready.wait();
                        worker_release.wait();
                    }
                });
                ready.wait();
                // The free parsers wait as production does, under a watchdog budget, so a loaded
                // test host never makes them miss the 2 ms deadline; the held one gives up at once.
                let acquire = GiveUpOn { pane_id: blocked };
                let outcome = sources.try_collect_with(&acquire, Duration::from_secs(5), || {});
                let wrong_success = outcome.is_ok();
                let why = outcome.err();
                release.wait();
                worker.join().unwrap();
                assert!(!wrong_success, "visible lock contention cannot assemble a partial frame");
                let why = why.unwrap();
                assert_eq!(
                    why,
                    FrameUnavailable::Contended { pane_id: blocked, images: image_lock }
                );
                if !image_lock {
                    assert!(
                        sources.image_visits.borrow().is_empty(),
                        "every parser is tried before any image"
                    );
                }
                assert_eq!(
                    Arc::strong_count(&pixel),
                    pixel_baseline,
                    "partial snapshots were released"
                );
                for entry in &sources.entries {
                    assert!(
                        entry.parser.try_lock().is_some(),
                        "all parser guards must be released"
                    );
                    assert!(
                        entry.images.try_lock().is_some(),
                        "image locks never escape the collector"
                    );
                }
                drop(sources);
                for (id, parsers, stores) in source_counts {
                    let pane = &app.registry.windows[&window].panes[&id];
                    assert_eq!(Arc::strong_count(&pane.parser), parsers);
                    assert_eq!(Arc::strong_count(&pane.inline_images), stores);
                }
                let before = app.registry.windows[&window].last_render;
                let stream_before = app.registry.windows[&window].stream_clock;
                let now = Instant::now();
                app.visible_frame_unavailable(window, why, true, now);
                let floor = app.registry.windows[&window].retry_not_before.unwrap();
                assert!(floor > now);
                assert_eq!(app.registry.windows[&window].last_render, before);
                assert_eq!(app.registry.windows[&window].stream_clock, stream_before);
                assert!(if child {
                    app.pending_redraw_windows.contains(&window)
                } else {
                    app.pending_redraw
                });
                app.visible_frame_unavailable(window, why, true, now + Duration::from_micros(1));
                assert_eq!(
                    app.registry.windows[&window].retry_not_before,
                    Some(floor),
                    "early attempts cannot postpone the floor"
                );
            }
        }
    }
}

/// With no barrier, clone observations and Arc counts prove hidden media was not visited or copied.
#[test]
fn hidden_media_clone_counts_stay_zero_and_sources_outlive_guards() {
    for child in [false, true] {
        for zoom in [false, true] {
            let (mut app, window, left, right, inactive) = fixture(child, zoom);
            let hidden = if zoom { left } else { inactive };
            let hidden_parser = Arc::clone(&app.registry.windows[&window].panes[&hidden].parser);
            let hidden_store =
                Arc::clone(&app.registry.windows[&window].panes[&hidden].inline_images);
            let pixel = Arc::clone(&hidden_store.lock()[0].bgra);
            let before = (
                Arc::strong_count(&hidden_parser),
                Arc::strong_count(&hidden_store),
                Arc::strong_count(&pixel),
            );
            let sources = sources(&mut app, window, child).ok().unwrap();
            let mut held = sources.try_collect(|| {}).ok().unwrap();
            assert_eq!(
                before,
                (
                    Arc::strong_count(&hidden_parser),
                    Arc::strong_count(&hidden_store),
                    Arc::strong_count(&pixel)
                )
            );
            assert!(!sources.image_visits.borrow().contains(&hidden));
            assert!(!sources.image_clones.borrow().iter().any(|(id, _)| *id == hidden));
            assert_eq!(sources.active_pos, usize::from(!zoom));
            assemble(&mut app, window, &sources, &mut held, |panes| {
                assert_eq!(panes.iter().filter(|pane| pane.is_active).count(), 1);
                assert_eq!(panes[sources.active_pos].id, right);
                for pane in panes {
                    pane.grid.mark_all_dirty();
                }
            });
            drop(held);
            for entry in &sources.entries {
                assert!(entry.parser.try_lock().is_some());
            }
        }
    }
}

/// The generation-capture callback runs once before any visible lock is attempted, even on failure.
#[test]
fn scheduling_snapshot_slot_precedes_every_collection_lock() {
    for child in [false, true] {
        let (mut app, window, _, _, _) = fixture(child, false);
        let sources = sources(&mut app, window, child).ok().unwrap();
        let count = std::cell::Cell::new(0);
        let held = sources
            .try_collect(|| {
                count.set(count.get() + 1);
                for entry in &sources.entries {
                    assert!(entry.parser.try_lock().is_some());
                    assert!(entry.images.try_lock().is_some());
                }
            })
            .ok()
            .unwrap();
        assert_eq!(count.get(), 1);
        drop(held);
        let parser = sources.entries[0].parser.lock();
        let rejected = sources.try_collect(|| count.set(count.get() + 1));
        assert!(matches!(rejected, Err(FrameUnavailable::Contended { images: false, .. })));
        assert_eq!(count.get(), 2);
        drop(parser);
    }
}

/// On a cache miss only the uniqueness set may allocate during validation. Build the actual
/// rectangles first and compare the returned storage and active index to a fresh tree walk.
#[test]
fn layout_validation_reuses_rects_and_allocates_at_most_one_set() {
    let outer = Rect::new(12.0, 8.0, 2048.0, 768.0);
    // Count leaves, not rectangles: a zoomed layout still validates its hidden siblings.
    let costs = [1, 2, 3, 4, 5, 32].map(|leaf_count| {
        let mut tree = PaneTree::leaf(1);
        for pane_id in 2..=leaf_count {
            assert!(tree.split(pane_id / 2, Direction::Right, pane_id));
        }
        let leaves = tree.leaves();
        assert_eq!(leaves.len() as u64, leaf_count);
        let active = leaves[leaves.len() / 2];
        [false, true].map(|zoomed| {
            if zoomed {
                assert!(tree.toggle_zoom(active));
            }
            let zoom = tree.zoomed_pane_id();
            assert_eq!(zoom, zoomed.then_some(active));
            let rects = tree.layout(outer);
            let storage = (rects.as_ptr(), rects.capacity());
            let exists = |pane_id| (1..=leaf_count).contains(&pane_id);
            let counter = crate::lib_tests::CountAllocations::start();
            let result = validate_layout(&leaves, rects, active, zoom, exists);
            let allocations = counter.count();
            drop(counter);

            let valid = result.unwrap();
            let fresh = tree.layout(outer);
            assert_eq!(valid.rects, fresh);
            assert_eq!((valid.rects.as_ptr(), valid.rects.capacity()), storage);
            assert_eq!(Some(valid.active_pos), fresh.iter().position(|(id, _)| *id == active));
            allocations
        })
    });
    assert_eq!(
        costs,
        [[0, 0], [0, 0], [0, 0], [0, 0], [1, 1], [1, 1]],
        "validation allocations [full, zoom] for 1, 2, 3, 4, 5, 32 leaves"
    );
}

/// Full and zoomed layouts must match exactly, not just their common prefix. Even malformed
/// rectangles cannot mask an earlier leaf, active-pane or zoom-owner error.
#[test]
fn layout_validation_preserves_order_and_checks_zoom_hidden_leaves() {
    use LayoutInvalid::*;
    let check = |leaves: &[u64], visible: &[u64], active, zoom, missing, expected| {
        let rects = visible.iter().map(|&id| (id, Rect::new(0.0, 0.0, 20.0, 10.0))).collect();
        let result = validate_layout(leaves, rects, active, zoom, |id| id != missing);
        assert_eq!(result.unwrap_err(), expected, "leaves={leaves:?} visible={visible:?}");
    };
    let leaves = &[8, 3, 5];
    check(leaves, &[8, 3], 5, None, 0, VisibleDisagrees);
    check(leaves, &[8, 3, 5, 9], 3, None, 0, VisibleDisagrees);
    check(leaves, &[3, 8, 5], 3, None, 0, VisibleDisagrees);
    check(leaves, &[], 3, Some(3), 0, VisibleDisagrees);
    check(leaves, &[8], 3, Some(3), 0, VisibleDisagrees);
    check(leaves, &[3, 5], 3, Some(3), 0, VisibleDisagrees);
    check(leaves, &[], 3, Some(5), 0, ZoomDisagrees(5));
    check(leaves, &[], 9, Some(5), 0, ActiveNotLeaf(9));
    check(leaves, &[3], 3, Some(3), 5, MissingPane(5));
    check(&[3, 8, 8], &[3], 3, Some(3), 0, DuplicatePane(8));
    check(&[8, 8, 5], &[], 9, Some(3), 5, DuplicatePane(8));
    check(&[5, 8, 8], &[], 9, Some(3), 5, MissingPane(5));
    // The scan and set must reject a hidden duplicate or missing pane before bad geometry.
    for ids in [&[8, 3, 5, 8][..], &[8, 3, 5, 2, 8][..]] {
        check(ids, &[3], 3, Some(3), 0, DuplicatePane(8));
        check(ids, &[], 9, Some(3), 5, MissingPane(5));
    }
    check(&[8, 8, 3, 2, 5], &[], 9, Some(3), 5, DuplicatePane(8));
    let large = &[8, 3, 5, 2, 4];
    check(large, &[], 9, Some(5), 0, ActiveNotLeaf(9));
    check(large, &[], 3, Some(5), 0, ZoomDisagrees(5));
    check(large, &[3, 5], 3, Some(3), 0, VisibleDisagrees);
}

/// Layout validation distinguishes each structural defect before any parser/media state is visited.
#[test]
fn layout_classifier_rejects_missing_duplicate_active_and_zoom_disagreement() {
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
    let classify = |leaves: &[u64], ids: &[u64], active, zoom, missing| {
        validate_layout(leaves, ids.iter().map(|id| (*id, rect)).collect(), active, zoom, |id| {
            id != missing
        })
        .err()
    };
    assert_eq!(classify(&[1, 2], &[1, 2], 2, None, 1), Some(LayoutInvalid::MissingPane(1)));
    assert_eq!(classify(&[1, 1], &[1, 1], 1, None, 0), Some(LayoutInvalid::DuplicatePane(1)));
    assert_eq!(classify(&[1, 2], &[1, 2], 3, None, 0), Some(LayoutInvalid::ActiveNotLeaf(3)));
    assert_eq!(classify(&[1, 2], &[1], 2, Some(1), 0), Some(LayoutInvalid::ZoomDisagrees(1)));
    assert_eq!(classify(&[1, 2], &[1, 2], 2, Some(3), 0), Some(LayoutInvalid::ZoomDisagrees(3)));
    assert_eq!(classify(&[1, 2], &[2, 1], 2, None, 0), Some(LayoutInvalid::VisibleDisagrees));
    assert_eq!(
        validate_layout(&[1, 2], vec![(1, rect), (2, rect)], 2, None, |_| true).unwrap().active_pos,
        1
    );
}

/// Both real adapters reject complete invalid layouts without assembly, timestamps, or retry scheduling.
#[test]
fn structural_invalidity_is_not_contention_in_either_role() {
    for child in [false, true] {
        for defect in 0..5 {
            let (mut app, window, left, right, _) = fixture(child, false);
            let state = app.registry.windows.get_mut(&window).unwrap();
            let before = state.last_render;
            let stream_before = state.stream_clock;
            let tab = &mut state.tab_states[0];
            let reason = match defect {
                0 => {
                    state.panes.remove_for_test(&left);
                    LayoutInvalid::MissingPane(left)
                }
                1 => {
                    tab.tree = PaneTree::leaf(right).into();
                    assert!(tab.tree.split(right, Direction::Right, right));
                    LayoutInvalid::DuplicatePane(right)
                }
                2 => {
                    tab.active_pane = u64::MAX;
                    LayoutInvalid::ActiveNotLeaf(u64::MAX)
                }
                3 => {
                    assert!(tab.tree.toggle_zoom(left));
                    LayoutInvalid::ZoomDisagrees(left)
                }
                _ => {
                    state.tab_states.clear();
                    LayoutInvalid::MissingTabState
                }
            };
            let parser = Arc::clone(&app.registry.windows[&window].panes[&right].parser);
            let baseline = Arc::strong_count(&parser);
            for _ in 0..2 {
                let mut assembled = false;
                let why = match sources(&mut app, window, child) {
                    Err(why) => why,
                    Ok(sources) => {
                        if let Ok(mut held) = sources.try_collect(|| {}) {
                            assemble(&mut app, window, &sources, &mut held, |_| assembled = true);
                        }
                        panic!("structural topology was accepted; assembled={assembled}");
                    }
                };
                assert!(!assembled);
                assert_eq!(why, FrameUnavailable::StructuralInvalid(reason));
                assert_eq!(
                    Arc::strong_count(&parser),
                    baseline,
                    "invalid layouts clone no source handle"
                );
                app.visible_frame_unavailable(window, why, false, Instant::now());
                let state = &app.registry.windows[&window];
                assert!(state.visible_frame_invalid);
                assert_eq!(state.retry_not_before, None);
                assert_eq!(state.last_render, before);
                assert_eq!(state.stream_clock, stream_before);
                assert!(!app.pending_redraw_windows.contains(&window));
                assert!(!app.pending_redraw);
            }
            let state = app.registry.windows.get_mut(&window).unwrap();
            if state.tab_states.is_empty() {
                state.tab_states.push(TabState::new(PaneTree::leaf(right), right));
            } else {
                state.tab_states[0] = TabState::new(PaneTree::leaf(right), right);
            }
            app.mark_window_redraw(window, super::super::super::redraw::RedrawCause::Topology);
            let valid = sources(&mut app, window, child).ok().unwrap();
            assert!(
                app.registry.windows[&window].visible_frame_invalid,
                "capturing valid topology does not yet complete the warning episode"
            );
            let held = valid.try_collect(|| {}).ok().unwrap();
            let state = app.registry.windows.get_mut(&window).unwrap();
            valid.reconcile_viewports(&mut state.panes, &held.guards).unwrap();
            state.coherent_frame_collected();
            assert!(!state.visible_frame_invalid, "successful reconciliation resets the episode");
        }
    }
}

/// A closing tab bar has no layout and must neither warn nor arm a retry.
#[test]
fn closing_tab_without_layout_is_silent_in_both_roles() {
    for child in [false, true] {
        let (mut app, window, _, _, _) = fixture(child, false);
        app.registry.windows.get_mut(&window).unwrap().tabs = Default::default();
        let why = sources(&mut app, window, child).err().unwrap();
        assert_eq!(why, FrameUnavailable::NoLayout);
        app.visible_frame_unavailable(window, why, false, Instant::now());
        assert!(!app.registry.windows[&window].visible_frame_invalid);
        assert_eq!(app.registry.windows[&window].retry_not_before, None);
    }
}

/// The captured viewport anchor rebases under the same held parser used by every PaneRender and active view.
#[test]
fn visible_frame_preserves_eviction_anchored_viewport_and_actual_active_index() {
    for child in [false, true] {
        let (mut app, window, _, right, _) = fixture(child, false);
        let parser = Arc::clone(&app.registry.windows[&window].panes[&right].parser);
        {
            let mut parser = parser.lock();
            parser.resize(20, 3);
            parser.grid_mut().set_scrollback_limit(10);
            for line_number in 0..18 {
                parser.advance(format!("line {line_number:03}\r\n").as_bytes());
            }
        }
        app.registry
            .windows
            .get_mut(&window)
            .unwrap()
            .panes
            .get_mut(&right)
            .unwrap()
            .pin_viewport_top(Some(4));
        let sources = sources(&mut app, window, child).ok().unwrap();
        for line_number in 18..21 {
            parser.lock().advance(format!("line {line_number:03}\r\n").as_bytes());
        }
        let mut held = sources.try_collect(|| {}).ok().unwrap();
        assert_eq!(sources.active_pos, 1);
        assemble(&mut app, window, &sources, &mut held, |panes| {
            assert_eq!(panes[1].id, right);
            assert!(panes[1].is_active);
            assert_eq!(panes[1].viewport_top_abs, Some(1));
        });
        assert_eq!(app.registry.windows[&window].panes[&right].viewport_top_abs, Some(1));
    }
}

/// Switching to a nonzero tab index captures only that tab, not the main/child fixture's first one.
#[test]
fn active_tab_index_is_captured_in_both_role_adapters() {
    for child in [false, true] {
        let (mut app, window, _, _, inactive) = fixture(child, false);
        app.registry.windows.get_mut(&window).unwrap().tabs.activate(1);
        let sources = sources(&mut app, window, child).ok().unwrap();
        assert_eq!(sources.tab_index, 1);
        assert_eq!(sources.active_pos, 0);
        assert_eq!(sources.active_id(), inactive);
        let mut held = sources.try_collect(|| {}).ok().unwrap();
        assemble(&mut app, window, &sources, &mut held, |panes| {
            assert_eq!(panes.len(), 1);
            assert_eq!(panes[0].id, inactive);
            assert!(panes[0].is_active);
        });
        assert_eq!(*sources.image_visits.borrow(), vec![inactive]);
    }
}

/// Both native-role handlers use the collector and its guarded PaneRender builder with no lifetime extension.
#[test]
fn production_roles_share_the_visible_collector_and_guarded_pane_builder() {
    let main = concat!(
        concat!(
            include_str!("window_event.rs"),
            "\n",
            include_str!("window_event_pointer.rs"),
            "\n",
            include_str!("window_event_redraw.rs")
        ),
        concat!(include_str!("window_keyboard.rs"), "\n", include_str!("window_keyboard_ime.rs")),
        include_str!("splitter_input.rs"),
        include_str!("window_pointer.rs")
    );
    let child = concat!(
        include_str!("child_window.rs"),
        include_str!("child_tabs.rs"),
        include_str!("splitter_input.rs"),
        include_str!("child_window_pointer.rs"),
        include_str!("child_window_redraw.rs")
    );
    assert!(main.contains("self.main_visible_frame_sources(outer)"));
    assert!(child.contains("self.child_visible_frame_sources(win_id, outer)"));
    for source in [main, child] {
        assert!(source.contains("sources.try_collect(|| self.snapshot_window_redraw(win_id))"));
        // Each adapter reconciles and applies receipts through the one helper, and lends its guards
        // through `HeldFrameSource`, whose `lend` alone builds the pane renders.
        assert!(source.contains("sources.reconcile_and_apply_receipts("));
        assert!(!source.contains("reconcile_viewports("));
        assert!(source.contains("HeldFrameSource {"));
        assert!(!source.contains("pane_renders("));
        assert!(!source.contains("std::mem::transmute"));
        assert!(!source.contains("inline_images_by_pane"));
        assert!(!source.contains("active pane guard collected above"));
    }
    let collector = concat!(
        include_str!("visible_frame.rs"),
        "\n",
        include_str!("visible_frame_acquire.rs"),
        "\n",
        include_str!("visible_frame_layout.rs"),
        "\n",
        include_str!("visible_frame_receipts.rs")
    )
    .replace("\r\n", "\n");
    let production = collector.as_str();
    assert_eq!(
        production.matches("self.reconcile_viewports(").count(),
        1,
        "only the helper reconciles"
    );
    let lend =
        production.split_once("    fn lend<R>(").unwrap().1.split_once("\n    }\n").unwrap().0;
    assert!(lend.contains("pane_renders("));
    assert_eq!(production.matches("fn pane_renders<").count(), 1, "defined once");
    assert_eq!(production.matches("pane_renders(").count(), 1, "called only by lend");
}

/// Inspect actual redraw code rather than allowing a comment to satisfy a call-order check.
fn scrollbar_source(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.chars().filter(|character| !character.is_whitespace()))
        .collect()
}

/// Both adapters must tick exactly once from their own registry and the captured traversal.
fn scrollbar_update(source: &str, owner: &str) -> usize {
    let call = "scrollbar_visibility::update_and_collect_iter(";
    assert_eq!(source.matches(call).count(), 1);
    let args =
        "sources.scrollbar_rects(),cursor,active_id,drag_pane,mode,scrollbar_motion,scrollbar_now";
    source.find(&format!("{call}&mut{owner}.scrollbar_vis,{args}")).expect("direct geometry loan")
}

/// Main's geometry-only scrollbar update, fade tick, and redraw request survive visible lock contention.
#[test]
fn main_scrollbar_service_precedes_collection_and_contention_exit() {
    let source = scrollbar_source(concat!(
        include_str!("window_event.rs"),
        "\n",
        include_str!("window_event_pointer.rs"),
        "\n",
        include_str!("window_event_redraw.rs")
    ));
    let layout = source.find("letsources=matchself.main_visible_frame_sources(outer)").unwrap();
    let collect = source[layout..]
        .find("letcollected=sources.try_collect(||self.snapshot_window_redraw(win_id));")
        .unwrap()
        + layout;
    let before_lock = &source[layout..collect];
    let tick = before_lock.find("letscrollbar_now=Instant::now();").unwrap();
    assert!(!before_lock.contains("sources.rects()") && !before_lock.contains(".collect"));
    let update = scrollbar_update(&source, "window") - layout;
    let fade = before_lock.find("scrollbar_visibility::is_animating(").unwrap();
    let redraw = before_lock
        .find("ifscrollbar_needs_more_frames{ifletSome(main_window)=self.main_window(){crate::app::frame_counters::request_native_redraw(main_window);}}")
        .unwrap();
    assert!(tick < update && update < fade && fade < redraw);
    assert!(!before_lock.contains(".parser") && !before_lock.contains(".inline_images"));
    let retry = source[collect..].find("self.visible_frame_unavailable(").unwrap() + collect;
    let render = source.find("r.render_releasing(").unwrap();
    let alpha = source.find("scrollbar_alpha:&scrollbar_alpha_map").unwrap();
    assert!(layout + redraw < collect && collect < retry && retry < render && render < alpha);
}

/// Child opacity uses the captured order only after a successful collection and receipt
/// reconciliation. A pending fade still wakes that child after its renderer consumes the map.
#[test]
fn child_scrollbar_service_follows_collection_and_reconciliation() {
    let source = scrollbar_source(include_str!("child_window_redraw.rs"));
    let capture =
        source.find("letsources=matchself.child_visible_frame_sources(win_id,outer)").unwrap();
    let collect = source
        .find("letcollected=sources.try_collect(||self.snapshot_window_redraw(win_id));")
        .unwrap();
    let reconcile =
        source.find("sources.reconcile_and_apply_receipts(child,&mutframe.guards)").unwrap();
    let coherent = source.find("child.coherent_frame_collected();").unwrap();
    let tick = source.find("letscrollbar_now=Instant::now();").unwrap();
    let update = scrollbar_update(&source, "child");
    let fade = source.find("scrollbar_visibility::is_animating(").unwrap();
    let render = source.find("r.render_releasing(").unwrap();
    let alpha = source.find("scrollbar_alpha:&scrollbar_alpha_map").unwrap();
    let redraw =
        source.find("ifscrollbar_needs_more_frames{child.request_window_redraw();}").unwrap();
    assert!(capture < collect && collect < reconcile && reconcile < coherent && coherent < tick);
    assert!(tick < update && update < fade && fade < render && render < alpha && alpha < redraw);
    assert!(!source[capture..update].contains("sources.rects()"));
    assert!(!source[tick..update].contains(".collect"));
}

/// Valid capture followed by malformed held guards stays one warning episode until reconciliation succeeds.
#[test]
fn postlock_structural_invalidity_stays_latched_until_valid_reconciliation() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        let last_render = app.registry.windows[&window].last_render;
        let stream_clock = app.registry.windows[&window].stream_clock;
        for attempt in 0..3 {
            let sources = sources(&mut app, window, child).ok().unwrap();
            assert_eq!(
                app.registry.windows[&window].visible_frame_invalid,
                attempt > 0,
                "valid capture cannot rearm a warning before held-frame validation",
            );
            let mut held = sources.try_collect(|| {}).ok().unwrap();
            // Both parsers are held, but their swapped order must reject the entire frame before viewport writes.
            held.guards.swap(0, 1);
            let state = app.registry.windows.get_mut(&window).unwrap();
            let before =
                [state.panes[&left].viewport_top_abs, state.panes[&right].viewport_top_abs];
            let why = sources.reconcile_viewports(&mut state.panes, &held.guards).err().unwrap();
            assert_eq!(why, FrameUnavailable::StructuralInvalid(LayoutInvalid::VisibleDisagrees));
            assert_eq!(
                before,
                [state.panes[&left].viewport_top_abs, state.panes[&right].viewport_top_abs]
            );
            drop(held);
            drop(sources);
            app.visible_frame_unavailable(window, why, false, Instant::now());
            let state = &app.registry.windows[&window];
            assert!(state.visible_frame_invalid);
            assert_eq!(state.retry_not_before, None);
            assert_eq!(state.last_render, last_render);
            assert_eq!(state.stream_clock, stream_clock);
            assert!(!app.pending_redraw && !app.pending_redraw_windows.contains(&window));
        }
        let valid = sources(&mut app, window, child).ok().unwrap();
        let held = valid.try_collect(|| {}).ok().unwrap();
        let state = app.registry.windows.get_mut(&window).unwrap();
        assert!(state.visible_frame_invalid);
        valid.reconcile_viewports(&mut state.panes, &held.guards).unwrap();
        // The real role handlers call this completion method only after their successful reconciliation branch.
        state.coherent_frame_collected();
        assert!(!state.visible_frame_invalid);
        assert_eq!(state.last_render, last_render);
        assert_eq!(state.stream_clock, stream_clock);
    }
}

/// Both roles reset the warning through successful held-frame completion, never from capture alone.
#[test]
fn warning_reset_is_after_reconciliation_in_both_production_roles() {
    let compact = |text: &str| -> String {
        text.lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .flat_map(|line| line.chars().filter(|character| !character.is_whitespace()))
            .collect()
    };
    let collector = compact(concat!(
        include_str!("visible_frame.rs"),
        "\n",
        include_str!("visible_frame_acquire.rs"),
        "\n",
        include_str!("visible_frame_layout.rs"),
        "\n",
        include_str!("visible_frame_receipts.rs")
    ));
    assert!(!collector.contains("visible_frame_invalid=false"));
    assert!(collector
        .contains("if!std::mem::replace(&mutwindow.visible_frame_invalid,true){tracing::warn!"));
    let owner = compact(include_str!("window_state.rs"));
    assert!(owner.contains("fncoherent_frame_collected(&mutself){self.retry_not_before=None;self.visible_frame_invalid=false;}"));
    for source in [
        concat!(
            concat!(
                include_str!("window_event.rs"),
                "\n",
                include_str!("window_event_pointer.rs"),
                "\n",
                include_str!("window_event_redraw.rs")
            ),
            concat!(
                include_str!("window_keyboard.rs"),
                "\n",
                include_str!("window_keyboard_ime.rs")
            ),
            include_str!("splitter_input.rs"),
            include_str!("window_pointer.rs")
        ),
        concat!(
            include_str!("child_window.rs"),
            include_str!("child_tabs.rs"),
            include_str!("splitter_input.rs"),
            include_str!("child_window_pointer.rs"),
            include_str!("child_window_redraw.rs")
        ),
    ] {
        let source = compact(source);
        let reconcile = source.find("sources.reconcile_and_apply_receipts(").unwrap();
        let complete =
            source[reconcile..].find(".coherent_frame_collected();").unwrap() + reconcile;
        let error = source[reconcile..complete].find("self.visible_frame_unavailable(").unwrap()
            + reconcile;
        assert!(
            source[error..complete].contains("return;"),
            "invalid reconciliation cannot reach completion"
        );
        assert_eq!(source.matches(".coherent_frame_collected();").count(), 1);
        assert!(!source[..reconcile].contains(".coherent_frame_collected();"));
    }
    let collector = concat!(
        include_str!("visible_frame.rs"),
        "\n",
        include_str!("visible_frame_acquire.rs"),
        "\n",
        include_str!("visible_frame_layout.rs"),
        "\n",
        include_str!("visible_frame_receipts.rs")
    );
    assert!(collector.contains("Closing or reaped window/tab: silent skip."));
    assert!(!collector.contains("or no renderer geometry yet"));
}
