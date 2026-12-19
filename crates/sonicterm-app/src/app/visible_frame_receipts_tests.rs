//! Presented frame receipts acknowledge only matching held-grid generations.

use super::super::visible_frame_tests::*;
use super::*;

thread_local! {
    pub(super) static ID_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn stable_receipts_check_one_identity_each_even_for_a_sparse_set() {
    // Build tickets before locking. A receipt's index is its pane slot, not its
    // ordinal in the subset that presented, and this work runs under all guards.
    for count in [32_usize, 4, 1] {
        let panes: Vec<_> =
            (0..count).map(|_| Arc::new(Mutex::new(Parser::new(Grid::new(8, 3))))).collect();
        let tickets: Vec<_> = panes
            .iter()
            .enumerate()
            .map(|(index, parser)| {
                let mut ticket = ticket_for(index as u64 + 10, parser);
                ticket.receipt.index = index;
                ticket
            })
            .collect();
        let rect = Rect::new(0.0, 0.0, 80.0, 60.0);
        let mut guards: ParserGuards<'_> = panes
            .iter()
            .enumerate()
            .map(|(index, parser)| (index as u64 + 10, parser.lock(), rect))
            .collect();
        ID_CHECKS.set(0);
        for ticket in &tickets {
            assert!(apply_ticket(ticket, &mut guards));
        }
        let all = ID_CHECKS.replace(0);
        assert!(apply_ticket(tickets.last().unwrap(), &mut guards));
        assert_eq!((all, ID_CHECKS.get()), (count, 1), "{count} panes");
    }
}

#[test]
fn moved_receipts_follow_the_parser_not_the_slot() {
    // A transferred pane disappears from its old owner. Reordering or shrinking the
    // receiving layout must not apply the ticket to a neighbour with the same shape.
    let target = Arc::new(Mutex::new(Parser::new(Grid::new(8, 3))));
    let other = Arc::new(Mutex::new(Parser::new(Grid::new(8, 3))));
    let rect = Rect::new(0.0, 0.0, 80.0, 60.0);
    for index in [0, usize::MAX] {
        target.lock().grid_mut().mark_all_dirty();
        let mut ticket = ticket_for(7, &target);
        ticket.receipt.index = index;
        let mut guards = vec![(8, other.lock(), rect)];
        assert!(!apply_ticket(&ticket, &mut guards));
        guards.push((7, target.lock(), rect));
        assert!(apply_ticket(&ticket, &mut guards));
        assert_eq!(guards[1].1.grid().dirty_count(), 0);
        assert!(guards[0].1.grid().dirty_count() > 0);
    }
}

/// The ticket rule on bare grids: a ticket applies only through the guard of its own pane and parser,
/// and only while size generation and screen epoch match. It clears the rows the frame drew and keeps
/// every row dirtied after assembly: a parse keeps the row it wrote, `mark_all_dirty` keeps every row.
/// A resize or a screen switch renumbers the rows, so it does not apply; nor does a pane that is not
/// held (switched away or removed while the VT worker still holds the parser) or an id now naming a
/// new parser.
#[test]
fn a_ticket_clears_only_its_own_unchanged_held_grid() {
    let parser = || Arc::new(Mutex::new(Parser::new(Grid::new(8, 3))));
    let rect = Rect::new(0.0, 0.0, 80.0, 60.0);
    // Each change, whether the ticket then applies, and the dirty rows left: `None` keeps them all.
    let changes: [TicketChange; 5] = [
        ("a parse", |parser| drop(parser.advance(b"x")), true, Some(1)),
        ("mark_all_dirty", |parser| parser.grid_mut().mark_all_dirty(), true, Some(3)),
        ("a resize", |parser| parser.grid_mut().resize(10, 3), false, None),
        ("a screen switch", |parser| parser.grid_mut().enter_alt_screen(), false, None),
        ("nothing", |_| {}, true, Some(0)),
    ];
    for (label, change, applies, left) in changes {
        let shared = parser();
        let ticket = ticket_for(7, &shared);
        change(&mut shared.lock());
        let before = shared.lock().grid().dirty_count();
        let mut guards = vec![(7, shared.lock(), rect)];
        let applied = apply_ticket(&ticket, &mut guards);
        drop(guards);
        assert_eq!(applied, applies, "{label}");
        let after = shared.lock().grid().dirty_count();
        assert_eq!(after, left.unwrap_or(before), "{label} keeps the dirt written after the frame");
    }

    let held_elsewhere = parser();
    let worker = Arc::clone(&held_elsewhere);
    let ticket = ticket_for(7, &held_elsewhere);
    let other = parser();
    let mut not_held = vec![(8, other.lock(), rect)];
    assert!(!apply_ticket(&ticket, &mut not_held), "a pane the collection does not hold");
    drop(not_held);
    let reused = parser();
    let mut new_parser = vec![(7, reused.lock(), rect)];
    assert!(!apply_ticket(&ticket, &mut new_parser), "an id now naming a new parser");
    drop(new_parser);
    assert!(worker.lock().grid().dirty_count() > 0, "the removed pane keeps its dirt");
}

/// Frame N's receipts are applied at N+1's collection, under its guards, after reconciliation: an
/// unchanged grid is cleared and the set emptied; a print after present keeps the row it wrote and
/// clears the rest, with no drop; a contended collection keeps the set for the next successful one; and a
/// structural failure returns before any receipt is touched. Both roles.
#[test]
fn receipts_from_one_frame_are_applied_at_the_next_collection() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        collect_next(&mut app, window, child).unwrap();
        assert!(dirty(&app, window, left).is_empty() && dirty(&app, window, right).is_empty());
        assert!(app.registry.windows[&window].pending_receipts.is_empty());
        assert_eq!(dropped(&app, window), 0);

        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        app.registry.windows[&window].panes[&right].parser.lock().advance(b"new");
        collect_next(&mut app, window, child).unwrap();
        assert!(dirty(&app, window, left).is_empty());
        assert!(!dirty(&app, window, right).is_empty(), "dirt written after present is kept");
        assert!(
            dirty(&app, window, right).len() < all_rows(&app, window, right).len(),
            "rows the frame drew and the print left alone are cleared"
        );
        assert_eq!(dropped(&app, window), 0, "the receipt still applies");

        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        let busy = Arc::clone(&app.registry.windows[&window].panes[&left].parser);
        let guard = busy.lock();
        assert!(matches!(
            collect_next(&mut app, window, child),
            Err(FrameUnavailable::Contended { .. })
        ));
        assert_eq!(
            app.registry.windows[&window].pending_receipts.len(),
            2,
            "a contended collection keeps the set"
        );
        drop(guard);
        collect_next(&mut app, window, child).unwrap();
        assert!(app.registry.windows[&window].pending_receipts.is_empty());
        assert!(dirty(&app, window, left).is_empty() && dirty(&app, window, right).is_empty());

        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        let swapped = sources(&mut app, window, child).ok().unwrap();
        let mut held = swapped.try_collect(|| {}).ok().unwrap();
        held.guards.swap(0, 1);
        let state = app.registry.windows.get_mut(&window).unwrap();
        let why = swapped.reconcile_and_apply_receipts(state, &mut held.guards).err().unwrap();
        assert_eq!(why, FrameUnavailable::StructuralInvalid(LayoutInvalid::VisibleDisagrees));
        assert_eq!(state.pending_receipts.len(), 2, "a structural failure touches no receipt");
        drop(held);
        drop(swapped);
        assert_eq!(dirty(&app, window, left), all_rows(&app, window, left));
        collect_next(&mut app, window, child).unwrap();
        assert!(dirty(&app, window, left).is_empty() && dirty(&app, window, right).is_empty());
    }
}

/// A pane switched away before the next collection is not held, so its receipt is dropped and its
/// dirt kept; once it is visible again the next presented frame's receipt clears it. Removing a pane
/// drops its tickets from the pending set.
#[test]
fn a_switched_away_pane_keeps_its_dirt_until_it_is_drawn_again() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        app.registry.windows.get_mut(&window).unwrap().tabs.activate(1);
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dirty(&app, window, left), all_rows(&app, window, left));
        assert_eq!(dirty(&app, window, right), all_rows(&app, window, right));
        assert_eq!(dropped(&app, window), 2);
        app.registry.windows.get_mut(&window).unwrap().tabs.activate(0);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        collect_next(&mut app, window, child).unwrap();
        assert!(dirty(&app, window, left).is_empty() && dirty(&app, window, right).is_empty());

        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        let state = app.registry.windows.get_mut(&window).unwrap();
        let removed = state.remove_pane(right).expect("the right pane leaves");
        drop(removed.into_state_for_test());
        assert!(state.pending_receipts.iter().all(|ticket| ticket.receipt.pane_id != right));
        assert_eq!(state.pending_receipts.len(), 1);
    }
}

/// A subset receipt applied at the next collection clears only its rows; after a later mark the same
/// receipt still applies but keeps every row that mark dirtied, so nothing is dropped.
#[test]
fn a_subset_receipt_clears_only_its_rows_at_the_next_collection() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        counted_and_dirty(&mut app, window, &[left, right]);
        let rows = sonicterm_render_model::AckRows::Rows([1].into_iter().collect());
        present_receipts(&mut app, window, child, rows.clone());
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dirty(&app, window, right), [0, 2]);

        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, rows);
        app.registry.windows[&window].panes[&right].parser.lock().grid_mut().mark_all_dirty();
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dirty(&app, window, right), [0, 1, 2], "a later mark keeps every row");
        assert_eq!(dropped(&app, window), 0);
    }
}

/// The App's source releases every parser guard when `lend` returns: inside the closure no visible
/// parser can be locked, and after it each one can.
#[test]
fn the_held_source_releases_its_guards_when_lend_returns() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        let sources = sources(&mut app, window, child).ok().unwrap();
        let held = sources.try_collect(|| {}).ok().unwrap();
        let state = app.registry.windows.get_mut(&window).unwrap();
        let viewports = sources.reconcile_viewports(&mut state.panes, &held.guards).unwrap();
        let parsers: Vec<_> =
            [left, right].iter().map(|id| Arc::clone(&state.panes[id].parser)).collect();
        let (broadcast, alpha) = (BTreeSet::new(), HashMap::new());
        let source = HeldFrameSource {
            guards: held.guards,
            custody: held.custody,
            images: held.images,
            viewports: &viewports,
            active: sources.active_id(),
            broadcast: &broadcast,
            scrollbar_alpha: &alpha,
        };
        let lent = source.lend(|panes| {
            assert!(parsers.iter().all(|parser| parser.try_lock().is_none()), "held while lent");
            panes.len()
        });
        assert_eq!(lent, 2);
        assert!(parsers.iter().all(|parser| parser.try_lock().is_some()), "released after lend");
    }
}

/// Both adapters collect, reconcile and apply receipts through the one helper, then move their guards
/// into the frame source; nothing reads a guard or re-locks a parser after the call, receipts are
/// stored only after it, and the reconciliation-error cleanup still releases everything.
#[test]
fn both_adapters_release_their_guards_through_the_one_call() {
    for (name, source, ok_arm) in [
        (
            "main",
            concat!(
                include_str!("window_event.rs"),
                "\n",
                include_str!("window_event_pointer.rs"),
                "\n",
                include_str!("window_event_redraw.rs")
            ),
            "Some(Ok(viewports)) =>",
        ),
        ("child", include_str!("child_window_redraw.rs"), "Ok(viewports) =>"),
    ] {
        let source = source.replace("\r\n", "\n");
        assert!(!source.contains("panes_slice"), "{name} keeps a borrowed pane slice");
        let collect = source.find("sources.try_collect(").unwrap();
        let reconcile = source.find("sources.reconcile_and_apply_receipts(").unwrap();
        let call = source.find("r.render_releasing(").unwrap();
        let store = source.find("sources.store_presented(").unwrap();
        assert!(collect < reconcile && reconcile < call && call < store, "{name} order");
        // The match's error arm ends at its first `return;`; past it only the successful path remains.
        let unavailable =
            source[reconcile..].find("self.visible_frame_unavailable(").unwrap() + reconcile;
        let error_end = source[unavailable..].find("return;").unwrap() + unavailable;
        let arms = &source[reconcile..error_end];
        assert!(arms.contains(ok_arm), "{name} binds the reconciled viewports");
        // The error arm drops the whole frame (guards first, by field order), then the sources.
        let cleanup = arms.find("drop(frame);").expect("error arm drops the whole frame");
        assert!(arms[cleanup..].contains("drop(sources);"));
        assert!(
            !source[error_end..call].contains("drop(frame)"),
            "{name} drops guards before the call"
        );
        let source_literal = &source[call..];
        assert!(
            source_literal.contains("HeldFrameSource {")
                && source_literal.contains("guards: std::mem::take(&mut frame.guards),")
        );
        let after = &source[call..];
        assert!(!after.contains("guards["), "{name} reads a guard after the call");
        assert!(!after.contains("try_lock"), "{name} re-locks a parser after the call");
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
    let helper = collector.split_once("fn reconcile_and_apply_receipts(").unwrap().1;
    let helper = helper.split_once("\n    }\n").unwrap().0;
    let reconciled = helper.find("self.reconcile_viewports(").unwrap();
    assert!(reconciled < helper.find("apply_ticket(").unwrap());
    assert!(helper[..helper.find("apply_ticket(").unwrap()].contains("?;"));
    // No production file renders through the compatibility wrapper.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![src];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && !path.to_string_lossy().ends_with("_tests.rs")
            {
                let text = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !text.contains("render_with_outcome("),
                    "{} uses the wrapper",
                    path.display()
                );
            }
        }
    }
}

// Use real guards with a fixed clock so a wide layout cannot exhaust the collection budget
// through preemption. Release the guards and build all input before measuring the store.
fn presented_batch(frame: &VisibleFrameSources) -> Vec<AckReceipt> {
    let held = receipt_guards(frame);
    held.guards
        .iter()
        .enumerate()
        .map(|(index, (id, parser, _))| {
            AckReceipt::of(index, *id, parser.grid(), sonicterm_render_model::AckRows::All)
        })
        .collect()
}

fn receipt_guards(frame: &VisibleFrameSources) -> HeldVisibleFrame<'_> {
    let script: Vec<_> =
        frame.entries.iter().map(|entry| (entry.id, ScriptedOutcome::Free)).collect();
    frame.try_collect_with(&ScriptedAcquire::new(&script), COLLECTION_LOCK_BUDGET, || {}).unwrap()
}

// A successful consume owns no tickets or weak parsers. Grow past half the retention bound
// one pane at a time to catch doubling that would discard a still-reusable buffer.
#[test]
fn receipt_storage_reuses_warm_batches_and_releases_oversized_storage() {
    use crate::app::{redraw::RETAINED_PANES, PaneState};
    use crate::lib_tests::CountAllocations;

    let mut warm = Vec::new();
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        let mut ids = vec![left, right];
        let half = RETAINED_PANES / 2;
        for count in [2, half + 1, half + 2, RETAINED_PANES, RETAINED_PANES + 1] {
            // Breadth-first splits keep the real tree shallow at the retention boundary.
            while ids.len() < count {
                let id = next_pane_id();
                let parser = Parser::new_with_staging_pool(
                    Grid::new(2, 1),
                    None,
                    Arc::clone(&app.capture_staging_pool),
                );
                let pane = PaneState::new_with_media_pool(
                    Arc::new(Mutex::new(parser)),
                    None,
                    &app.inline_media_pool,
                );
                let state = app.registry.windows.get_mut(&window).unwrap();
                assert!(state.tab_states[0].tree.split(ids[ids.len() / 2], Direction::Right, id));
                state.panes.insert_for_test(id, pane);
                ids.push(id);
            }
            for repeat in [false, true] {
                counted_and_dirty(&mut app, window, &ids);
                let frame = sources(&mut app, window, child).unwrap();
                let receipts = presented_batch(&frame);
                assert_eq!(receipts.len(), count);
                let weak: Vec<_> =
                    frame.entries.iter().map(|entry| Arc::weak_count(&entry.parser)).collect();
                let state = app.registry.windows.get_mut(&window).unwrap();
                let counter = CountAllocations::start();
                frame.store_presented(&mut state.pending_receipts, receipts);
                let allocations = counter.count();
                drop(counter);
                if count == 2 && !repeat {
                    assert!(allocations > 0, "cold store must allocate");
                }
                assert_eq!(state.pending_receipts.len(), count);
                for (entry, &before) in frame.entries.iter().zip(&weak) {
                    assert_eq!(Arc::weak_count(&entry.parser), before + 1);
                }
                let next = sources(&mut app, window, child).unwrap();
                let mut held = receipt_guards(&next);
                let state = app.registry.windows.get_mut(&window).unwrap();
                if count > RETAINED_PANES && !repeat {
                    // Even oversized storage is still live until a successful reconciliation.
                    held.guards.swap(0, 1);
                    assert_eq!(
                        next.reconcile_and_apply_receipts(state, &mut held.guards).err(),
                        Some(FrameUnavailable::StructuralInvalid(LayoutInvalid::VisibleDisagrees))
                    );
                    assert_eq!(state.pending_receipts.len(), count);
                    held.guards.swap(0, 1);
                }
                next.reconcile_and_apply_receipts(state, &mut held.guards).unwrap();
                assert!(held.guards.iter().all(|(_, parser, _)| parser.grid().dirty_count() == 0));
                assert!(state.pending_receipts.is_empty());
                let retained = state.pending_receipts.capacity();
                assert!(retained <= RETAINED_PANES);
                if count > RETAINED_PANES {
                    assert_eq!(retained, 0, "release oversized storage after consumption");
                } else if repeat {
                    warm.push((child, count, allocations, retained));
                }
                for (entry, before) in frame.entries.iter().zip(weak) {
                    assert_eq!(Arc::weak_count(&entry.parser), before);
                }
                assert_eq!(dropped(&app, window), 0);
            }
        }
    }
    assert!(
        warm.iter().all(|&(_, count, allocations, retained)| allocations == 0 && retained >= count),
        "warm (child, panes, allocations, retained): {warm:?}"
    );
}

// Empty input and failed reconciliation preserve the exact bound batch for a later retry.
// Nonempty input replaces it even when neither the slot nor the pane id can bind.
#[test]
fn receipt_storage_distinguishes_no_present_and_failed_collection_from_invalid_replacement() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        counted_and_dirty(&mut app, window, &[left, right]);
        let frame = sources(&mut app, window, child).unwrap();
        let mut batch = presented_batch(&frame);
        let state = app.registry.windows.get_mut(&window).unwrap();
        let pending = &mut state.pending_receipts;
        let weak = || [0_usize, 1].map(|index| Arc::weak_count(&frame.entries[index].parser));
        let before = weak();
        frame.store_presented(pending, batch.clone());
        let storage = (pending.as_ptr(), pending.capacity());
        frame.store_presented(pending, Vec::new());
        assert!(pending.iter().map(|ticket| &ticket.receipt).eq(&batch));
        let mut held = receipt_guards(&frame);
        held.guards.swap(0, 1);
        assert_eq!(
            frame.reconcile_and_apply_receipts(state, &mut held.guards).err(),
            Some(FrameUnavailable::StructuralInvalid(LayoutInvalid::VisibleDisagrees))
        );
        drop(held);
        let pending = &mut state.pending_receipts;
        assert_eq!((pending.as_ptr(), pending.capacity()), storage);
        assert!(pending.iter().map(|ticket| &ticket.receipt).eq(&batch));
        for (ticket, entry) in pending.iter().zip(&frame.entries) {
            assert_eq!(ticket.parser.as_ptr(), Arc::as_ptr(&entry.parser));
        }
        batch[0].index = usize::MAX;
        batch[1].pane_id = left;
        frame.store_presented(pending, batch);
        assert!(pending.is_empty());
        assert_eq!(weak(), before, "invalid replacement releases both prior bindings");
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dropped(&app, window), 0);
        for id in [left, right] {
            assert_eq!(dirty(&app, window, id), all_rows(&app, window, id));
        }
    }
}

// Reverse the split and move the left parser contents to a new address. Its grid still
// matches, so only the weak binding rejects it; the moved right pane keeps its row mask.
#[test]
fn receipt_storage_reordered_panes_keep_only_matching_parser_coverage() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        counted_and_dirty(&mut app, window, &[left, right]);
        let frame = sources(&mut app, window, child).unwrap();
        let mut batch = presented_batch(&frame);
        batch[1].rows = sonicterm_render_model::AckRows::Rows([1].into_iter().collect());
        let state = app.registry.windows.get_mut(&window).unwrap();
        frame.store_presented(&mut state.pending_receipts, batch);
        let tree = &mut state.tab_states[0].tree;
        assert!(tree.close(left));
        assert!(tree.split(right, Direction::Right, left));
        assert_eq!(tree.leaves(), [right, left]);
        let parser = &mut state.panes.get_mut(&left).unwrap().parser;
        let original = std::mem::replace(&mut *parser.lock(), Parser::new(Grid::new(2, 1)));
        assert!(state.pending_receipts[0].receipt.matches(original.grid()));
        *parser = Arc::new(Mutex::new(original));
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dirty(&app, window, left), all_rows(&app, window, left));
        assert_eq!(dirty(&app, window, right), [0, 2]);
        assert_eq!(dropped(&app, window), 1);
        assert!(app.registry.windows[&window].pending_receipts.is_empty());
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dropped(&app, window), 1, "no stale credit survives consumption");
    }
}

/// A frame that did not present returns no receipts, and storing them leaves the window's pending
/// set exactly as it was; a presented frame's receipts replace the set.
#[test]
fn a_frame_that_did_not_present_leaves_the_pending_set_unchanged() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
        let sources = sources(&mut app, window, child).ok().unwrap();
        let state = app.registry.windows.get_mut(&window).unwrap();
        let receipts = |state: &WindowState| -> Vec<AckReceipt> {
            state.pending_receipts.iter().map(|ticket| ticket.receipt.clone()).collect()
        };
        let before = receipts(state);
        assert_eq!(before.len(), 2);
        sources.store_presented(&mut state.pending_receipts, Vec::new());
        assert_eq!(receipts(state), before, "no receipts leave the set unchanged");
        sources.store_presented(&mut state.pending_receipts, vec![before[0].clone()]);
        assert_eq!(receipts(state), [before[0].clone()], "a presented frame replaces the set");
    }
}

/// Hidden, parked and stopped windows make no frame attempt, so a presented frame's receipts and
/// every pane's dirt wait. On show, unpark or recovery the next successful collection applies the
/// set: matching receipts clear their dirt, and after recovery marks every pane dirty they are
/// dropped with the dirt kept. Closing the window drops the set with its state.
#[test]
fn a_suppressed_window_keeps_its_pending_set_until_its_next_collection() {
    for child in [false, true] {
        for mode in ["hide", "park", "stop"] {
            let (mut app, window, left, right, _) = fixture(child, false);
            counted_and_dirty(&mut app, window, &[left, right]);
            present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
            // Pacing would allow a frame now, so only the suppression can refuse it.
            let paced = |app: &mut App| {
                let state = app.registry.windows.get_mut(&window).unwrap();
                state.last_render = Instant::now() - Duration::from_secs(1);
                state.stream_clock = state.last_render;
            };
            suppress(&mut app, window, child, mode, true);
            paced(&mut app);
            assert!(!app.begin_window_redraw(window, Instant::now()), "{mode}: no frame attempt");
            assert_eq!(
                app.registry.windows[&window].pending_receipts.len(),
                2,
                "{mode} keeps the set"
            );
            assert_eq!(
                dirty(&app, window, left),
                all_rows(&app, window, left),
                "{mode} keeps dirt"
            );
            suppress(&mut app, window, child, mode, false);
            paced(&mut app);
            assert!(
                app.begin_window_redraw(window, Instant::now()),
                "{mode}: restored, it attempts"
            );
            if mode == "stop" {
                // Recovery marks every pane dirty, as production does after a device rebuild.
                crate::app::pane_refresh::mark_all_panes_dirty(
                    &app.registry.windows[&window].panes,
                );
            }
            collect_next(&mut app, window, child).unwrap();
            assert!(
                app.registry.windows[&window].pending_receipts.is_empty(),
                "{mode}: the set is applied"
            );
            if mode == "stop" {
                assert_eq!(dirty(&app, window, left), all_rows(&app, window, left));
                assert_eq!(dropped(&app, window), 0, "receipts apply and keep the recovery's dirt");
            } else {
                assert!(
                    dirty(&app, window, left).is_empty() && dirty(&app, window, right).is_empty()
                );
            }
            present_receipts(&mut app, window, child, sonicterm_render_model::AckRows::All);
            let parser = Arc::clone(&app.registry.windows[&window].panes[&left].parser);
            let tickets_and_others = Arc::weak_count(&parser);
            drop(app.registry.remove_window(window));
            assert!(Arc::weak_count(&parser) < tickets_and_others, "closing drops the tickets");
        }
    }
}

/// A partial frame's `Rows` receipt, applied at the next collection through the pending set in
/// both adapters, clears only its rows and never advances the grid's dirty generation; once a
/// resize renumbers the rows, the same receipt is dropped and every dirty bit is kept.
#[test]
fn a_rows_receipt_keeps_the_dirty_generation_and_a_mismatch_keeps_every_bit() {
    for child in [false, true] {
        let (mut app, window, left, right, _) = fixture(child, false);
        let generation = |app: &App| {
            app.registry.windows[&window].panes[&right].parser.lock().grid().dirty_generation()
        };
        counted_and_dirty(&mut app, window, &[left, right]);
        let rows = sonicterm_render_model::AckRows::Rows([1].into_iter().collect());
        present_receipts(&mut app, window, child, rows.clone());
        let before = generation(&app);
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dirty(&app, window, right), [0, 2], "only the receipt's row is cleared");
        assert_eq!(generation(&app), before, "acknowledging never advances the generation");

        counted_and_dirty(&mut app, window, &[left, right]);
        present_receipts(&mut app, window, child, rows);
        {
            let parser = Arc::clone(&app.registry.windows[&window].panes[&right].parser);
            let mut parser = parser.lock();
            let grid = parser.grid_mut();
            let (cols, rows) = (grid.cols, grid.rows);
            grid.resize(cols, rows + 1);
        }
        let dropped_before = dropped(&app, window);
        collect_next(&mut app, window, child).unwrap();
        assert_eq!(dirty(&app, window, right), all_rows(&app, window, right), "child={child}");
        assert_eq!(dropped(&app, window), dropped_before + 1, "the mismatched receipt is dropped");
    }
}

/// Test 20 at the App seam, both adapters, through the pending set. The scrolled pane has 16 rows
/// over 100 history rows. Viewed from absolute row 90 with only live row 15 dirty, that row is raw
/// slot 25, below the view: an offscreen-only `Noop` issues no receipt and another pane's partial
/// frame gives this pane `Rows(empty)`, so both keep it dirty while the peer keeps every row but
/// the one its own receipt names. Viewed from row 97 with live rows 5 and 15 dirty (slots 8 and
/// 18), `Rows({5})` clears live row 5 and keeps live row 15. No application advances the
/// scrolled grid's dirty generation.
#[test]
fn scrolled_view_row_receipts_clear_only_drawn_live_rows_at_the_next_collection() {
    type Receipts = fn(u64, u64) -> Option<sonicterm_render_model::AckRows>;
    /// One case: its label, the view top, the dirty live rows, the receipts, the scrolled pane's
    /// rows left dirty, and the one peer row its receipt clears.
    type Case = (&'static str, u64, &'static [usize], Receipts, &'static [usize], Option<usize>);
    let cases: [Case; 3] = [
        ("offscreen-only Noop", 90, &[15], |_, _| None, &[15], None),
        (
            "another pane's partial frame",
            90,
            &[15],
            |pane, scrolled| {
                Some(if pane == scrolled {
                    sonicterm_render_model::AckRows::Rows(Default::default())
                } else {
                    sonicterm_render_model::AckRows::Rows([0].into_iter().collect())
                })
            },
            &[15],
            Some(0),
        ),
        (
            "live row 5 drawn",
            97,
            &[5, 15],
            |pane, scrolled| {
                (pane == scrolled)
                    .then(|| sonicterm_render_model::AckRows::Rows([5].into_iter().collect()))
            },
            &[15],
            None,
        ),
    ];
    for child in [false, true] {
        for (name, view_top, dirty_live_rows, receipts_for, kept, peer_cleared) in cases {
            let (mut app, window, peer, scrolled, _) = fixture(child, false);
            let parser = Arc::clone(&app.registry.windows[&window].panes[&scrolled].parser);
            {
                let mut parser = parser.lock();
                let grid = parser.grid_mut();
                grid.resize(20, 16);
                grid.goto(15, 0);
                for _ in 0..100 {
                    grid.linefeed();
                }
                grid.clear_dirty();
                for row in dirty_live_rows {
                    grid.goto(*row as u16, 0);
                    grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
                }
            }
            app.registry.windows[&window].panes[&peer].parser.lock().grid_mut().mark_all_dirty();
            app.registry
                .windows
                .get_mut(&window)
                .unwrap()
                .panes
                .get_mut(&scrolled)
                .unwrap()
                .viewport_top_abs = Some(view_top);
            let (scrollback_len, view_rows, generation) = {
                let parser = parser.lock();
                let grid = parser.grid();
                (grid.scrollback_len() as u64, grid.rows, grid.dirty_generation())
            };
            assert_eq!((view_rows, scrollback_len), (16, 100), "{name}: the fixture's dimensions");
            // Live row 15's raw slot is past the 16-row view at either top; live row 5 is slot 8
            // from row 97.
            assert_eq!(scrollback_len + 15 - view_top, if view_top == 90 { 25 } else { 18 });
            assert_eq!(slot_of_live_row(scrollback_len, view_top, view_rows, 15), None, "{name}");
            if view_top == 97 {
                assert_eq!(slot_of_live_row(scrollback_len, 97, view_rows, 5), Some(8), "{name}");
            }
            assert_eq!(dirty(&app, window, scrolled), dirty_live_rows, "{name}: dirt before");
            let peer_rows = all_rows(&app, window, peer);
            assert_eq!(dirty(&app, window, peer), peer_rows, "{name}: the peer starts all dirty");

            present_pane_receipts(&mut app, window, child, |pane| receipts_for(pane, scrolled));
            collect_next(&mut app, window, child).unwrap();
            assert_eq!(dirty(&app, window, scrolled), kept, "child={child} {name}");
            assert_eq!(
                parser.lock().grid().dirty_generation(),
                generation,
                "child={child} {name}: acknowledging never advances the generation"
            );
            assert_eq!(dropped(&app, window), 0, "child={child} {name}: no receipt is dropped");
            let peer_kept: Vec<usize> =
                peer_rows.into_iter().filter(|row| Some(*row) != peer_cleared).collect();
            assert_eq!(dirty(&app, window, peer), peer_kept, "child={child} {name}: the peer");
        }
    }
}

/// A real press-pane drag with a fixed 100-row travel and 100 px of available track.
fn thumb_fixture(child: bool) -> (App, WindowId, u64) {
    use crate::app::scrollbar_input::ScrollbarDragState;
    use sonicterm_cfg::config::ScrollbarMode;
    use sonicterm_ui::scrollbar::{Rect as BarRect, ScrollbarGeometry};
    let (mut app, owner, _, pane_id, _) = fixture(child, false);
    let window = app.registry.windows.get_mut(&owner).unwrap();
    let pane = &window.panes[&pane_id];
    let mut parser = pane.parser.lock();
    for _ in 0..100 {
        parser.grid_mut().scroll_up(1);
    }
    assert_eq!(parser.grid().scrollback_len(), 100);
    let geometry = ScrollbarGeometry {
        track_rect: BarRect::new(190.0, 0.0, 8.0, 120.0),
        thumb_rect: BarRect::new(190.0, 100.0, 8.0, 20.0),
    };
    let drag = ScrollbarDragState {
        pane_id,
        geometry,
        press_y: 100.0,
        grab_offset: 0.0,
        viewport_rows: 3,
        total_rows: 103,
    };
    let binding =
        crate::app::scrollbar_input::ThumbBinding::capture(window, pane_id, parser.grid());
    drop(parser);
    window.mouse_down = true;
    window.begin_scrollbar_drag(drag, ScrollbarMode::Auto, Instant::now());
    window.thumb_binding = binding;
    (app, owner, pane_id)
}

/// Both native cursor routes must remain nonblocking, even when the final motion is followed
/// by release while a parser is still held. The holder has a deadline to detect a blocking read.
fn busy_thumb_release(child: bool) {
    use sonicterm_cfg::config::ScrollbarMode;
    use std::sync::mpsc;
    let (mut app, owner, pane_id) = thumb_fixture(child);
    let parser = app.registry.windows[&owner].panes[&pane_id].parser.clone();
    let (ready, acquired) = mpsc::channel();
    let (release, done) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = parser.lock();
        ready.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(3)).is_ok()
    });
    acquired.recv().unwrap();
    for position in [15.0, 40.0] {
        let point = winit::dpi::PhysicalPosition::new(191.0, position);
        if child {
            assert!(app.handle_child_cursor_moved_chrome(owner, &point));
        } else {
            app.handle_main_cursor_moved(point);
        }
    }
    let window = app.registry.windows.get_mut(&owner).unwrap();
    window.end_scrollbar_drag(ScrollbarMode::Auto, Instant::now());
    window.mouse_down = false;
    let _ = release.send(());
    assert!(holder.join().unwrap(), "motion waited for the press pane");
    let frame = thumb_frame(&mut app, owner, child);
    assert_eq!(frame.active, Some(40));
    assert_eq!(frame.of(pane_id), Some(40));
    assert_eq!(app.registry.windows[&owner].panes[&pane_id].viewport_top_abs, Some(40));
}

/// Use the same post-sync reconciliation helper as both production frame adapters.
fn thumb_frame(app: &mut App, owner: WindowId, child: bool) -> FrameViewports {
    let captured = sources(app, owner, child).unwrap();
    let mut frame = captured.try_collect(|| ()).ok().unwrap();
    captured
        .reconcile_and_apply_receipts(
            app.registry.windows.get_mut(&owner).unwrap(),
            &mut frame.guards,
        )
        .unwrap()
}

#[test]
fn main_busy_thumb_keeps_the_last_position_after_release() {
    // Missing the final parser probe must not leave the main window at its starting position.
    busy_thumb_release(false);
}

#[test]
fn child_busy_thumb_keeps_the_last_position_after_release() {
    // The child must finish motion dispatch while the worker still holds the parser.
    busy_thumb_release(true);
}

/// Move with the actual press geometry. The caller can hold the parser on this thread because
/// the shared motion helper is probe-only; the adapter tests above bound any blocking regression.
fn move_thumb_to(window: &mut WindowState, target: u16) {
    let point = sonicterm_ui::scrollbar::Point::new(191.0, f32::from(target));
    assert!(window.move_thumb(point, sonicterm_cfg::config::ScrollbarMode::Auto));
}

#[test]
fn busy_and_immediate_thumb_moves_supersede_each_other_in_order() {
    // Applying a queued target in a frame must not cancel the remainder of the same drag.
    // Conversely a successful motion before the frame must discard the queued target.
    for child in [false, true] {
        let (mut app, owner, pane) = thumb_fixture(child);
        let parser = Arc::clone(&app.registry.windows[&owner].panes[&pane].parser);
        let held = parser.lock();
        move_thumb_to(app.registry.windows.get_mut(&owner).unwrap(), 10);
        drop(held);
        move_thumb_to(app.registry.windows.get_mut(&owner).unwrap(), 25);
        assert_eq!(thumb_frame(&mut app, owner, child).active, Some(25));
        let held = parser.lock();
        move_thumb_to(app.registry.windows.get_mut(&owner).unwrap(), 60);
        drop(held);
        assert_eq!(thumb_frame(&mut app, owner, child).active, Some(60));
        move_thumb_to(app.registry.windows.get_mut(&owner).unwrap(), 100);
        assert_eq!(thumb_frame(&mut app, owner, child).active, None);
    }
}

/// A queued move to the live tail replaces the pin already reconciled for the press pane.
/// Changing focus within the split must leave the new active pane's own pin untouched.
#[test]
fn queued_thumb_tail_clears_only_the_press_panes_frame_projection() {
    for child in [false, true] {
        for switch_focus in [false, true] {
            let (mut app, owner, pane) = thumb_fixture(child);
            let window = app.registry.windows.get_mut(&owner).unwrap();
            let sibling = window.tab_states[0].tree.leaves()[0];
            assert_ne!(sibling, pane);
            let peer = window.panes.get_mut(&sibling).unwrap();
            peer.parser.lock().grid_mut().scroll_up(1);
            peer.pin_viewport_top(Some(0));
            move_thumb_to(window, 25);
            let parser = Arc::clone(&window.panes[&pane].parser);
            let held = parser.lock();
            move_thumb_to(window, 100);
            assert!(window.thumb_binding.as_ref().unwrap().pending());
            assert_eq!(window.panes[&pane].viewport_top_abs, Some(25));
            drop(held);
            if switch_focus {
                let change = window.begin_pane_focus_change(sibling).unwrap();
                window.finish_pane_focus_change(change);
            }
            let frame = thumb_frame(&mut app, owner, child);
            assert_eq!(frame.of(pane), None);
            assert_eq!(frame.of(sibling), Some(0));
            assert_eq!(frame.active, switch_focus.then_some(0));
            assert_eq!(app.registry.windows[&owner].panes[&pane].viewport_top_abs, None);
        }
    }
}

#[test]
fn thumb_survives_eviction_and_commits_only_once_after_release() {
    // Eviction rebases a pin but does not represent a new user command. A later deliberate
    // move is measured against the current live top, not a stale history length.
    for child in [false, true] {
        let (mut app, owner, pane) = thumb_fixture(child);
        let parser = Arc::clone(&app.registry.windows[&owner].panes[&pane].parser);
        move_thumb_to(app.registry.windows.get_mut(&owner).unwrap(), 60);
        parser.lock().grid_mut().set_scrollback_limit(90);
        assert_eq!(thumb_frame(&mut app, owner, child).active, Some(50));
        let held = parser.lock();
        let state = app.registry.windows.get_mut(&owner).unwrap();
        move_thumb_to(state, 75);
        state.end_scrollbar_drag(sonicterm_cfg::config::ScrollbarMode::Auto, Instant::now());
        drop(held);
        assert_eq!(thumb_frame(&mut app, owner, child).active, Some(75));
        assert!(app.registry.windows[&owner].thumb_binding.is_none());
        parser.lock().grid_mut().set_scrollback_limit(80);
        assert_eq!(thumb_frame(&mut app, owner, child).active, Some(65));
    }
}

#[test]
fn newer_viewport_commands_and_stale_owners_cancel_pending_thumbs() {
    // A same-position repin, direct compatibility write, tab round trip, transfer, replaced
    // parser, screen or size invalidates the intent. No subsequent motion may revive it.
    for child in [false, true] {
        for action in
            ["repin", "release", "legacy", "tabs", "transfer", "parser", "screen", "size", "blur"]
        {
            let (mut app, owner, pane) = thumb_fixture(child);
            let parser = Arc::clone(&app.registry.windows[&owner].panes[&pane].parser);
            let held = parser.lock();
            let state = app.registry.windows.get_mut(&owner).unwrap();
            move_thumb_to(state, 40);
            drop(held);
            match action {
                "repin" => state.panes.get_mut(&pane).unwrap().pin_viewport_top(None),
                "release" => {
                    state.panes.get_mut(&pane).unwrap().release_viewport();
                }
                "legacy" => state.panes.get_mut(&pane).unwrap().viewport_top_abs = Some(30),
                "tabs" => {
                    state.tabs.activate(1);
                    state.tabs.activate(0);
                }
                "transfer" => {
                    let detached = state.panes.detach(pane).unwrap();
                    assert!(state.panes.attach(detached).is_ok());
                }
                "parser" => {
                    let mut grid = Grid::new(20, 3);
                    for _ in 0..100 {
                        grid.scroll_up(1);
                    }
                    state.panes.get_mut(&pane).unwrap().parser =
                        Arc::new(Mutex::new(Parser::new(grid)));
                }
                "screen" => {
                    let mut guard = parser.lock();
                    guard.grid_mut().enter_alt_screen();
                    guard.grid_mut().leave_alt_screen();
                }
                "size" => parser.lock().resize(22, 3),
                "blur" => app.handle_window_focus_changed(owner, false),
                _ => unreachable!(),
            }
            let frame = thumb_frame(&mut app, owner, child);
            assert_ne!(frame.active, Some(40), "{action}");
            let state = app.registry.windows.get_mut(&owner).unwrap();
            assert!(state.thumb_binding.is_none(), "{action}");
            let _ = state.move_thumb(
                sonicterm_ui::scrollbar::Point::new(191.0, 55.0),
                sonicterm_cfg::config::ScrollbarMode::Auto,
            );
            assert_ne!(state.panes[&pane].viewport_top_abs, Some(55), "{action}");
        }
    }
}

#[test]
fn press_time_legacy_projection_is_adopted_but_a_revert_supersedes_it() {
    // A compatibility projection can precede its first reconciliation. Refresh the binding
    // after adoption, but cancel when a direct write reverts it before the frame.
    for revert in [false, true] {
        let (mut app, owner, pane) = thumb_fixture(false);
        let state = app.registry.windows.get_mut(&owner).unwrap();
        state.panes.get_mut(&pane).unwrap().viewport_top_abs = Some(22);
        let parser = Arc::clone(&state.panes[&pane].parser);
        let held = parser.lock();
        state.thumb_binding =
            crate::app::scrollbar_input::ThumbBinding::capture(state, pane, held.grid());
        if revert {
            state.panes.get_mut(&pane).unwrap().viewport_top_abs = None;
        }
        drop(held);
        let _ = thumb_frame(&mut app, owner, false);
        move_thumb_to(app.registry.windows.get_mut(&owner).unwrap(), 40);
        let expected = if revert { None } else { Some(40) };
        assert_eq!(thumb_frame(&mut app, owner, false).active, expected);
    }
}
