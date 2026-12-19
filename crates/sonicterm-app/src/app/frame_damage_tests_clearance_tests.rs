//! Worker clearance of the row ceilings produced by successful presentations.

use super::*;
use crate::lib_tests::CountAllocations;

/// A full receipt needs no temporary mask once the presented stamps and pending
/// clearance are warm. A pin covers only the displayed live prefix, never its hidden tail.
#[test]
fn settle_full_reuses_warm_storage_without_allocating() {
    let control = CountAllocations::start();
    let spill: RowSet = (0..129).collect();
    assert!(control.count() > 0 && control.peak_bytes() > 0);
    drop(control);
    assert!(spill.iter().eq(0..129));

    let costs = [(128, 0), (129, 0), (512, 0), (4096, 0), (512, 383)].map(|(height, history)| {
        let mut source = Source::new();
        source.parser.resize(8, height);
        source.grid().scroll_up(history);
        let top = (history != 0).then_some(0);
        let live = height - history;
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        present(&mut ledger, &source.publish_at(KEY, top), AckRows::All, &pending);
        let stamps = ledger.presented.as_ref().unwrap().rows.as_ptr();
        let queued = pending.take().unwrap();
        let ceilings = queued.rows.as_ptr();
        queued.restore();
        let charged = pending.retained_row_bytes();
        source.grid().row_mut(live - 1)[0].ch = 'x';
        let view = source.publish_at(KEY, top);
        let ticket = start(&mut ledger, &view);
        assert!(ticket.damage.iter().eq([usize::from(live - 1)]));
        let drawn = receipt(&view, AckRows::All);
        let generation = drawn.dirty_generation;
        // Leave the newer edit outside the scope and outside this receipt's authority.
        source.grid().row_mut(live - 1)[0].ch = 'y';
        let counter = CountAllocations::start();
        let result = ledger.settle(ticket, &view, FrameSettlement::Presented, drawn, &pending);
        let cost = (counter.count(), counter.peak_bytes());
        drop(counter);

        let expected = if top.is_some() {
            ReceiptCoverage::Partial
        } else {
            ReceiptCoverage::Complete { output_generation: view.output_generation }
        };
        assert_eq!(result, expected);
        assert_eq!(ledger.presented.as_ref().unwrap().rows.as_ptr(), stamps);
        assert!(start(&mut ledger, &view).damage.is_empty());
        assert_eq!(pending.retained_row_bytes(), charged);
        let batch = pending.take().unwrap();
        assert_eq!(batch.rows.as_ptr(), ceilings);
        assert_eq!(batch.rows.len(), usize::from(height));
        for (row, &ceiling) in batch.rows.iter().enumerate() {
            assert_eq!(ceiling, (row < usize::from(live)).then_some(generation));
        }
        assert!(batch.apply(KEY, PANE, source.grid()));
        assert!(source.grid().dirty_rows().eq(usize::from(live - 1)..usize::from(height)));
        drop(batch);
        assert_eq!(pending.retained_row_bytes(), 0);
        cost
    });
    assert_eq!(costs, [(0, 0); 5], "warm full settlement (calls, peak bytes)");
}

/// A history-only draw must neither queue a batch nor replace an earlier live
/// receipt, even when the pin has a different request identity.
#[test]
fn settle_full_history_only_leaves_the_mailbox_untouched() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let live = source.publish();
    present(&mut ledger, &live, subset(&[2]), &pending);
    let queued = pending.take().unwrap();
    let address = queued.rows.as_ptr();
    queued.restore();
    source.grid().scroll_up(4);
    let history = source.publish_at(KEY, Some(0));
    assert!(!Arc::ptr_eq(live.request(), history.request()));
    for queued in [true, false] {
        let ticket = start(&mut ledger, &history);
        assert!(ticket.damage.is_empty());
        let drawn = receipt(&history, AckRows::All);
        // With no live stamps, even a new projection needs no clearance or row storage.
        let counter = CountAllocations::start();
        let result = ledger.settle(ticket, &history, FrameSettlement::Presented, drawn, &pending);
        let cost = (counter.count(), counter.peak_bytes());
        drop(counter);
        assert_eq!(result, ReceiptCoverage::Partial);
        assert_eq!(cost, (0, 0));
        assert_eq!(pending.has_pending(), queued);
        if queued {
            let batch = pending.take().unwrap();
            assert_eq!(batch.rows.as_ptr(), address);
            assert_eq!(batch.request.as_ptr(), Arc::as_ptr(live.request()));
            assert_eq!(batch.rows.as_ref(), &[None, None, Some(0), None]);
        }
        assert_eq!(pending.retained_row_bytes(), 0);
        assert_eq!(source.grid().dirty_count(), 4);
    }
}

/// A full merge takes the per-row maximum, including a queued ceiling wider than
/// the current generation. Adjacent rows must not inherit that ceiling.
#[test]
fn settle_full_preserves_the_maximum_only_on_its_own_row() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let view = source.publish();
    present(&mut ledger, &view, subset(&[1]), &pending);
    let mut queued = pending.take().unwrap();
    // Seed a boundary value without advancing the real grid clock through every generation.
    Arc::get_mut(queued.batch.as_mut().unwrap()).unwrap().rows[1] = Some(u64::MAX);
    queued.restore();
    present(&mut ledger, &view, AckRows::All, &pending);
    let batch = pending.take().unwrap();
    assert_eq!(batch.rows.as_ref(), &[Some(0), Some(u64::MAX), Some(0), Some(0)]);
}

/// A spilled partial mask clears just its valid rows. An extra bit defeats complete
/// coverage, and a mask with no valid rows cannot create a clearance batch.
#[test]
fn settle_full_keeps_sparse_empty_and_out_of_range_masks_distinct() {
    for mask in [&[][..], &[129], &[128], &[128, 129]] {
        let mut source = Source::new();
        source.parser.resize(8, 129);
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        present(&mut ledger, &source.publish(), AckRows::All, &pending);
        assert!(pending.apply(KEY, PANE, source.grid()));
        source.grid().row_mut(128)[0].ch = 'x';
        let view = source.publish();
        let ticket = start(&mut ledger, &view);
        let drawn = receipt(&view, subset(mask));
        let result = ledger.settle(ticket, &view, FrameSettlement::Presented, drawn, &pending);
        let expected = if mask == [128] {
            ReceiptCoverage::Complete { output_generation: view.output_generation }
        } else {
            ReceiptCoverage::Partial
        };
        assert_eq!(result, expected, "mask {mask:?}");
        assert_eq!(pending.apply(KEY, PANE, source.grid()), mask.contains(&128));
        assert_eq!(source.grid().is_row_dirty(128), !mask.contains(&128));
    }
}

// Build the ticket and the renderer's mask before counting. Only settlement, not the
// producer's freeze or the worker's later clearance, must reuse the warm storage.
fn measure_sparse_settle(
    ledger: &mut PaneDamage,
    ticket: DamageTicket,
    view: &View,
    drawn: AckReceipt,
    pending: &DirtyClearance,
) -> (ReceiptCoverage, (u64, usize)) {
    let counter = CountAllocations::start();
    let result = ledger.settle(ticket, view, FrameSettlement::Presented, drawn, pending);
    let cost = (counter.count(), counter.peak_bytes());
    drop(counter);
    (result, cost)
}

// A lone bottom edit is complete unless the receipt also names a row outside the grid.
// The extra bit denies generation credit, not clearance of the valid row.
#[test]
fn settle_sparse_warm_bottom_and_distant_suffix_need_no_temporary_mask() {
    let control = CountAllocations::start();
    let spill: RowSet = [4095].into_iter().collect();
    let positive = (control.count(), control.peak_bytes());
    drop(control);
    assert!(spill.contains(4095) && positive.0 > 0 && positive.1 > 0);

    let costs = [(128, false), (129, false), (512, false), (4096, false), (4096, true)].map(
        |(height, clipped)| {
            let mut source = Source::new();
            source.parser.resize(8, height);
            let mut ledger = PaneDamage::default();
            let pending = DirtyClearance::default();
            let first = source.publish();
            present(&mut ledger, &first, AckRows::All, &pending);
            let stamps = ledger.presented.as_ref().unwrap().rows.as_ptr();
            let queued = pending.take().unwrap();
            let ceilings = queued.rows.as_ptr();
            let previous = first.payload.grid.dirty_generation();
            queued.restore();
            let charged = pending.retained_row_bytes();
            let bottom = height - 1;
            source.grid().row_mut(bottom)[0].ch = 'x';
            let view = source.publish();
            let generation = view.payload.grid.dirty_generation();
            assert!(generation > previous);
            let ticket = start(&mut ledger, &view);
            assert!(ticket.damage.iter().eq([usize::from(bottom)]));
            let rows = [usize::from(bottom), 65534];
            let mask = if clipped { &rows[..] } else { &rows[..1] };
            let drawn = receipt(&view, subset(mask));
            // The queued baseline predates this neighbour; only the original bottom edit
            // may clear. Also rewrite the bottom on exact masks to test its own ceiling.
            source.grid().row_mut(bottom - 1)[0].ch = 'n';
            if !clipped {
                source.grid().row_mut(bottom)[0].ch = 'y';
            }
            let (result, cost) = measure_sparse_settle(&mut ledger, ticket, &view, drawn, &pending);
            let expected = if clipped {
                ReceiptCoverage::Partial
            } else {
                ReceiptCoverage::Complete { output_generation: view.output_generation }
            };
            assert_eq!(result, expected);
            assert_eq!(ledger.presented.as_ref().unwrap().rows.as_ptr(), stamps);
            assert!(start(&mut ledger, &view).damage.is_empty());
            assert_eq!(pending.retained_row_bytes(), charged);
            let batch = pending.take().unwrap();
            assert_eq!(batch.rows.as_ptr(), ceilings);
            assert_eq!(batch.rows.len(), usize::from(height));
            assert!(batch.rows[..usize::from(bottom)].iter().all(|&limit| limit == Some(previous)));
            assert_eq!(batch.rows[usize::from(bottom)], Some(generation));
            assert!(batch.apply(KEY, PANE, source.grid()));
            let end = if clipped { bottom } else { height };
            assert!(source.grid().dirty_rows().eq(usize::from(bottom - 1)..usize::from(end)));
            drop(batch);
            assert_eq!(pending.retained_row_bytes(), 0);
            cost
        },
    );
    assert_eq!(costs, [(0, 0); 5], "warm sparse settlement (calls, peak bytes)");
}

// The bottom row and the first invalid bit share a spilled word. Equality with the
// height must deny complete coverage without dropping the valid row's clearance.
#[test]
fn settle_sparse_warm_first_invalid_bit_denies_complete_coverage() {
    let mut source = Source::new();
    source.parser.resize(8, 129);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    source.grid().row_mut(128)[0].ch = 'x';
    let view = source.publish();
    let ticket = start(&mut ledger, &view);
    assert!(ticket.damage.iter().eq([128]));
    let drawn = receipt(&view, subset(&[128, 129]));
    let (result, cost) = measure_sparse_settle(&mut ledger, ticket, &view, drawn, &pending);
    assert_eq!(result, ReceiptCoverage::Partial);
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_count(), 0);
    assert_eq!(cost, (0, 0));
}

// A pin leaves live rows 0..=128. A mask with holes, the first hidden live row and a
// distant suffix must advance only the two drawn ceilings, not an intervening dirty row.
#[test]
fn settle_sparse_warm_pin_clips_hidden_rows_and_preserves_undrawn_damage() {
    let mut source = Source::new();
    source.parser.resize(8, 512);
    source.grid().scroll_up(383);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish_at(KEY, Some(0));
    present(&mut ledger, &first, AckRows::All, &pending);
    let previous = first.payload.grid.dirty_generation();
    for row in [0, 127, 128, 129] {
        source.grid().row_mut(row)[0].ch = 'x';
    }
    let view = source.publish_at(KEY, Some(0));
    let generation = view.payload.grid.dirty_generation();
    let ticket = start(&mut ledger, &view);
    assert!(ticket.damage.iter().eq([0, 127, 128]));
    let drawn = receipt(&view, subset(&[0, 128, 129, 65534]));
    let (result, cost) = measure_sparse_settle(&mut ledger, ticket, &view, drawn, &pending);
    assert_eq!(result, ReceiptCoverage::Partial);
    assert!(start(&mut ledger, &view).damage.iter().eq([127]));
    let batch = pending.take().unwrap();
    assert_eq!(batch.rows[0], Some(generation));
    assert_eq!(batch.rows[127], Some(previous));
    assert_eq!(batch.rows[128], Some(generation));
    assert!(batch.rows[129..].iter().all(Option::is_none));
    assert!(batch.apply(KEY, PANE, source.grid()));
    assert!(source.grid().dirty_rows().eq(std::iter::once(127).chain(129..512)));
    assert_eq!(cost, (0, 0));
}

// A receipt with no drawn live bit must not replace another request's queued ceilings
// or create a batch on an empty mailbox, even if its high bit forced a heap mask.
#[test]
fn settle_sparse_no_live_bits_leave_queued_and_empty_mailboxes_untouched() {
    let cases: [(u16, &[usize]); 4] =
        [(0, &[]), (0, &[129, 65534]), (1, &[128, 65534]), (129, &[0, 65534])];
    for (history, mask) in cases {
        let mut source = Source::new();
        source.parser.resize(8, 129);
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        let first = source.publish();
        present(&mut ledger, &first, subset(&[2]), &pending);
        let queued = pending.take().unwrap();
        let ceilings = queued.rows.as_ptr();
        let expected = queued.rows.clone();
        queued.restore();
        let charged = pending.retained_row_bytes();
        source.grid().scroll_up(history);
        let view = source.publish_at(KEY, Some(0));
        assert!(!Arc::ptr_eq(first.request(), view.request()));
        // Warm just the new projection, leaving the original mailbox entirely independent.
        present(&mut ledger, &view, subset(&[]), &DirtyClearance::default());
        for queued in [true, false] {
            let ticket = start(&mut ledger, &view);
            assert!(ticket.damage.iter().eq(0..usize::from(129 - history)));
            let drawn = receipt(&view, subset(mask));
            let (result, cost) = measure_sparse_settle(&mut ledger, ticket, &view, drawn, &pending);
            assert_eq!(result, ReceiptCoverage::Partial);
            assert_eq!(cost, (0, 0));
            assert_eq!(pending.has_pending(), queued);
            assert_eq!(pending.retained_row_bytes(), if queued { charged } else { 0 });
            if queued {
                let batch = pending.take().unwrap();
                assert_eq!(batch.request.as_ptr(), Arc::as_ptr(first.request()));
                assert_eq!(batch.rows.as_ptr(), ceilings);
                assert_eq!(batch.rows, expected);
            }
            assert_eq!(pending.retained_row_bytes(), 0);
            assert_eq!(source.grid().dirty_count(), 129);
        }
    }
}

// A complete, uniform ceiling needs no temporary storage, even at generation zero.
// Measure only the worker's apply, after taking the batch and writing a later edit.
#[test]
fn clearance_uniform_full_batch_allocates_nothing_and_keeps_later_dirt() {
    // The first two words fit inline. Adding the next bit calibrates the counter on a spill.
    let control = CountAllocations::start();
    let mut mask: RowSet = (0..128).collect();
    let inline = (control.count(), control.peak_bytes());
    drop(control);
    assert_eq!(inline, (0, 0));
    assert!(mask.contains(127) && !mask.contains(128));
    assert!(mask.iter().eq(0..128));
    let control = CountAllocations::start();
    mask.insert(128);
    let positive = (control.count(), control.peak_bytes());
    drop(control);
    assert_eq!(positive.0, 1);
    assert!(positive.1 > 0 && mask.contains(127));
    assert!(mask.iter().eq(0..=128));

    let costs = [4, 128, 512].map(|height| {
        let mut source = Source::new();
        source.parser.resize(8, height);
        if height != 4 {
            source.grid().mark_all_dirty();
        }
        let view = source.publish();
        let generation = view.payload.grid.dirty_generation();
        assert_eq!(generation == 0, height == 4);
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        present(&mut ledger, &view, AckRows::All, &pending);
        let batch = pending.take().unwrap();
        assert_eq!(batch.rows.len(), usize::from(height));
        assert!(batch.rows.iter().all(|&ceiling| ceiling == Some(generation)));
        let grid = source.grid();
        assert_eq!(grid.dirty_count(), usize::from(height));
        let later = height / 2;
        grid.row_mut(later)[0].ch = 'x';
        let written = grid.dirty_generation();
        assert!(written > generation);

        let counter = CountAllocations::start();
        let applied = batch.apply(KEY, PANE, grid);
        let cost = (counter.count(), counter.peak_bytes());
        drop(counter);
        assert!(applied);
        assert!(grid.dirty_rows().eq([usize::from(later)]));
        assert_eq!(grid.dirty_generation(), written);
        cost
    });
    assert_eq!(costs, [(0, 0); 3], "clearance (allocations, peak bytes) at 4, 128, 512 rows");
}

// A hole between equal ceilings is not generation zero. Keep that unseen row and a
// presented row edited after capture while clearing the other acknowledged rows.
#[test]
fn clearance_uniform_with_a_hole_cannot_clear_the_unseen_row() {
    let mut source = Source::new();
    let pending = DirtyClearance::default();
    present(&mut PaneDamage::default(), &source.publish(), subset(&[0, 2, 3]), &pending);
    let batch = pending.take().unwrap();
    assert_eq!(batch.rows.as_ref(), &[Some(0), None, Some(0), Some(0)]);
    source.grid().row_mut(2)[0].ch = 'x';
    assert!(batch.apply(KEY, PANE, source.grid()));
    assert!(source.grid().dirty_rows().eq([1, 2]));
}

// All rows have a ceiling, but only the middle row was redrawn. The older ceiling
// must protect row zero, and using it everywhere would leave the redraw dirty too.
#[test]
fn clearance_mixed_full_batch_respects_per_row_ceilings() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    source.grid().row_mut(0)[0].ch = 'x';
    source.grid().row_mut(2)[0].ch = 'y';
    let next = source.publish();
    let newer = next.payload.grid.dirty_generation();
    assert!(newer > 0);
    present(&mut ledger, &next, subset(&[2]), &pending);
    let batch = pending.take().unwrap();
    assert_eq!(batch.rows.as_ref(), &[Some(0), Some(0), Some(newer), Some(0)]);
    assert!(batch.apply(KEY, PANE, source.grid()));
    assert!(source.grid().dirty_rows().eq([0]));
}

// Freeze outside the counter. Only acknowledged dirty bits may change, never their write stamps,
// the cells, or the generation, revision and screen state checked by matches_grid.
fn measure_clearance(batch: &Ceilings, grid: &mut Grid) -> (u64, usize) {
    let before = grid.freeze_view(None);
    let counter = CountAllocations::start();
    let applied = batch.apply(KEY, PANE, grid);
    let cost = (counter.count(), counter.peak_bytes());
    drop(counter);
    assert!(applied);
    assert!(before.matches_grid(grid));
    let after = grid.freeze_view(None);
    for slot in 0..before.rows() {
        let stamp = before.slot_dirty_stamp(slot).unwrap();
        let ceiling = batch.rows.get(usize::from(slot)).copied().flatten();
        let dirty = before.is_row_dirty(slot) && ceiling.is_none_or(|limit| stamp > limit);
        assert_eq!(after.is_row_dirty(slot), dirty, "slot {slot}, ceiling {ceiling:?}");
        assert_eq!(after.slot_dirty_stamp(slot), Some(stamp));
        let abs = before.slot_abs(slot).unwrap();
        assert_eq!(after.row_content_seq_at_abs(abs), before.row_content_seq_at_abs(abs));
        assert_eq!(after.row_at_abs(abs), before.row_at_abs(abs));
    }
    cost
}

// A sparse receipt leaves holes even at generation zero. A second partial presentation advances
// only its own ceiling, not the earlier receipt or the later write at the bottom of the screen.
#[test]
fn clearance_sparse_and_mixed_batches_need_no_worker_storage() {
    let control = CountAllocations::start();
    let mask: RowSet = (0..512).step_by(2).collect();
    let positive = (control.count(), control.peak_bytes());
    drop(control);
    assert!(positive.0 > 0 && positive.1 > 0 && mask.contains(510));

    let costs = [4, 65, 128, 512].map(|height| {
        [false, true].map(|mixed| {
            let mut source = Source::new();
            source.parser.resize(8, height);
            let mut ledger = PaneDamage::default();
            let pending = DirtyClearance::default();
            let first = source.publish();
            let generation = first.payload.grid.dirty_generation();
            let bottom = usize::from(height - 1);
            let rows = (0..=bottom).filter(|&row| row % 2 == 0 || row == bottom).collect();
            present(&mut ledger, &first, AckRows::Rows(rows), &pending);
            let mut second = generation;
            if mixed {
                source.grid().row_mut(0)[0].ch = 'x';
                source.grid().row_mut(2)[0].ch = 'y';
                let next = source.publish();
                second = next.payload.grid.dirty_generation();
                assert!(second > generation);
                present(&mut ledger, &next, subset(&[2]), &pending);
            }
            let batch = pending.take().unwrap();
            assert_eq!(batch.rows[0], Some(generation));
            assert_eq!(batch.rows[1], None);
            assert_eq!(batch.rows[2], Some(second));
            assert_eq!(batch.rows[bottom], Some(generation));
            source.grid().row_mut(height - 1)[0].ch = 'z';
            measure_clearance(&batch, source.grid())
        })
    });
    assert_eq!(costs, [[(0, 0); 2]; 4], "sparse and mixed (allocations, peak bytes)");
}

// Give every row its own real write generation without publishing a whole frame for each one.
// A short slice cannot cover the final row; an extra ceiling cannot authorize a different row.
#[test]
fn clearance_distinct_ceilings_need_no_worker_storage() {
    let costs = [4, 65, 128, 512].map(|height| {
        let mut source = Source::new();
        source.parser.resize(8, height);
        let pending = DirtyClearance::default();
        present(&mut PaneDamage::default(), &source.publish(), AckRows::All, &pending);
        // Artificial lengths belong to a test copy, never the mailbox's charged slice.
        let batch = &mut (*pending.take().unwrap()).clone();
        let grid = source.grid();
        for slot in 0..height {
            grid.row_mut(slot)[0].ch = 'a';
            batch.rows[usize::from(slot)] = Some(grid.dirty_generation());
        }
        grid.row_mut(1)[0].ch = 'b';
        grid.clear_dirty_rows(&[1].into_iter().collect());
        grid.row_mut(2)[0].ch = 'c';
        if height == 4 {
            batch.rows = batch.rows[..3].into();
        } else if height == 65 {
            let mut rows = batch.rows.to_vec();
            rows.push(Some(u64::MAX));
            batch.rows = rows.into_boxed_slice();
        }
        measure_clearance(batch, grid)
    });
    assert_eq!(costs, [(0, 0); 4], "distinct ceilings (allocations, peak bytes)");
}

// A stale owner must not clear even one eligible row or mark clean rows dirty.
#[test]
fn clearance_uniform_full_batch_rejects_stale_authority_without_mutation() {
    let mut source = Source::new();
    let pending = DirtyClearance::default();
    present(&mut PaneDamage::default(), &source.publish(), AckRows::All, &pending);
    let batch = pending.take().unwrap();
    let grid = source.grid();
    grid.clear_dirty_rows(&[1, 3].into_iter().collect());
    let generation = grid.dirty_generation();
    let stale = ViewKey { owner_epoch: KEY.owner_epoch + 1, ..KEY };
    assert!(!batch.apply(stale, PANE, grid));
    assert!(grid.dirty_rows().eq([0, 2]));
    assert_eq!(grid.dirty_generation(), generation);
}

/// Restoring a detached batch transfers its charge. Repeated UI probes cannot keep a
/// second owner alive or force a replacement allocation when another row coalesces.
#[test]
fn clearance_charge_restore_preserves_unique_storage_across_merge() {
    let mut source = Source::new();
    let view = source.publish();
    let pending = DirtyClearance::default();
    present(&mut PaneDamage::default(), &view, subset(&[0]), &pending);
    let first = pending.take().unwrap();
    let bytes = std::mem::size_of_val(first.rows.as_ref());
    let address = first.rows.as_ptr();
    let authority = first.authority;
    let request = first.request.clone();
    assert_eq!(pending.retained_row_bytes(), bytes);
    assert!(!pending.has_pending());
    first.restore();
    assert!(pending.has_pending());
    assert_eq!(pending.retained_row_bytes(), bytes);
    let acknowledged: RowSet = [2].into_iter().collect();
    let counter = CountAllocations::start();
    pending.merge(request, authority, acknowledged.iter(), 7);
    let calls = counter.count();
    drop(counter);
    assert_eq!(calls, 0);
    let merged = pending.take().unwrap();
    assert_eq!(Arc::strong_count(merged.batch.as_ref().unwrap()), 1);
    assert_eq!(merged.rows.as_ptr(), address);
    assert_eq!(merged.rows.as_ref(), &[Some(0), None, Some(7), None]);
    assert_eq!(pending.retained_row_bytes(), bytes);
    // Observe destruction only after the last take: a weak alias would prevent a unique merge.
    let released = Arc::downgrade(merged.batch.as_ref().unwrap());
    drop(merged);
    assert!(released.upgrade().is_none());
    assert_eq!(pending.retained_row_bytes(), 0);
}

/// A worker unwind releases only its own allocation. A queued replacement at a different
/// height remains charged until the last take drops, without depending on the new grid.
#[test]
fn clearance_charge_unwind_drops_only_the_detached_slice() {
    let mut source = Source::new();
    let pending = DirtyClearance::default();
    let mut ledger = PaneDamage::default();
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    let taken = pending.take().unwrap();
    let original = std::mem::size_of_val(taken.rows.as_ref());
    source.parser.resize(8, 65);
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    let replacement = 65 * std::mem::size_of::<Option<u64>>();
    assert_eq!(pending.retained_row_bytes(), original + replacement);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = taken;
        panic!("unwind with a detached batch");
    }));
    assert!(unwound.is_err());
    assert_eq!(pending.retained_row_bytes(), replacement);
    let current = pending.take().unwrap();
    assert_eq!(current.rows.len(), 65);
    assert!(pending.take().is_none());
    assert_eq!(pending.retained_row_bytes(), replacement);
    drop(current);
    assert_eq!(pending.retained_row_bytes(), 0);
}

/// A merge that unwinds before publication must retire both newly allocated and reused
/// storage. Inject an invalid internal row directly, beyond the public settlement filter.
#[test]
fn clearance_charge_interrupted_merge_leaves_no_orphaned_bytes() {
    let mut source = Source::new();
    let view = source.publish();
    let authority = Authority::of(KEY, PANE, GridRead::Frozen(&view.payload.grid));
    let invalid: RowSet = [usize::from(authority.rows)].into_iter().collect();
    for reuse in [false, true] {
        let pending = DirtyClearance::default();
        if reuse {
            present(&mut PaneDamage::default(), &view, AckRows::All, &pending);
            assert!(pending.retained_row_bytes() > 0);
        }
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pending.merge(Arc::downgrade(view.request()), authority, invalid.iter(), 0);
        }));
        assert!(unwound.is_err());
        assert!(!pending.has_pending());
        assert_eq!(pending.retained_row_bytes(), 0);
    }
}
