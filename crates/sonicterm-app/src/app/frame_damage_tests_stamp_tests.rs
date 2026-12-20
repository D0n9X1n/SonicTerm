//! Storage and identity of the UI's last presented live rows.

use super::*;

/// Grid content uses 63 bits, but dirty generations may use all 64. Changing only the
/// highest bit of either input must distinguish two presentations.
#[test]
fn damage_stamp_size_preserves_independent_content_and_dirty_extremes() {
    let max_content = (1_u64 << 63) - 1;
    for content in [0, max_content] {
        let clean = RowStamp::new(content, 0).unwrap();
        let dirty = RowStamp::new(content, u64::MAX).unwrap();
        assert_eq!(clean.content.get(), content + 1);
        assert_eq!((clean.dirty, dirty.dirty), (0, u64::MAX));
        assert!(clean != dirty);
        assert!(dirty != RowStamp::new(content, max_content).unwrap());
        assert!(dirty != RowStamp::new(content ^ (1 << 62), u64::MAX).unwrap());
    }
}

/// The last encodable value must not collide with an overflow or a missing receipt.
#[test]
fn damage_stamp_size_rejects_content_overflow_without_wrapping() {
    for dirty in [0, u64::MAX] {
        let last = RowStamp::new(u64::MAX - 1, dirty).unwrap();
        assert_eq!(last.content.get(), u64::MAX);
        assert!(RowStamp::new(u64::MAX, dirty).is_none());
    }
}

/// The boxed slice covers just the displayed live prefix, including holes. Measure the
/// retained slice after draining producer clearance, not a ticket or the frozen slots.
#[test]
fn damage_stamp_size_bounds_live_and_history_pinned_baselines() {
    let cases = [(4, 0), (128, 0), (256, 128), (512, 511), (512, 512)];
    let sizes = cases.map(|(height, history)| {
        let mut source = Source::new();
        source.parser.resize(8, height);
        source.grid().scroll_up(history);
        let view = source.publish_at(KEY, (history != 0).then_some(0));
        let live = usize::from(height - history);
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        assert_eq!(ledger.retained_row_bytes(), 0);
        present(&mut ledger, &view, AckRows::All, &pending);
        assert_eq!(pending.apply(KEY, PANE, source.grid()), live != 0);
        assert!(source.grid().dirty_rows().eq(live..usize::from(height)));
        assert!(start(&mut ledger, &view).damage.is_empty());
        let rows = &ledger.presented.as_ref().unwrap().rows;
        let bytes = ledger.retained_row_bytes();
        assert_eq!(rows.len(), live);
        assert_eq!(bytes, std::mem::size_of_val(rows.as_ref()));
        assert_eq!(bytes == 0, live == 0);
        (live, bytes)
    });
    assert!(sizes.iter().all(|&(live, bytes)| bytes <= live * 16), "(live rows, bytes): {sizes:?}");
}

/// A fresh row has two valid zero stamps. Only the missing receipt leaves a hole, and
/// filling it must complete the frame without redrawing either neighboring zero stamp.
#[test]
fn damage_stamp_size_zero_stamps_are_not_unacknowledged_holes() {
    let mut source = Source::new();
    let view = source.publish();
    let grid = &view.payload.grid;
    for slot in 0..grid.rows() {
        assert_eq!(grid.row_content_seq_at_abs(u64::from(slot)), Some(0));
        assert_eq!(grid.slot_dirty_stamp(slot), Some(0));
    }
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &view, subset(&[0, 2, 3]), &pending);
    let rows = &ledger.presented.as_ref().unwrap().rows;
    assert!(rows.iter().map(Option::is_some).eq([true, false, true, true]));
    let bytes = ledger.retained_row_bytes();
    assert_eq!(bytes, std::mem::size_of_val(rows.as_ref()));
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert!(source.grid().dirty_rows().eq([1]));
    let remaining = start(&mut ledger, &view);
    assert!(remaining.damage.iter().eq([1]));
    assert_eq!(
        ledger.settle(
            remaining,
            &view,
            FrameSettlement::Presented,
            receipt(&view, subset(&[1])),
            &pending,
        ),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_count(), 0);
    assert!(start(&mut ledger, &view).damage.is_empty());
    assert_eq!(ledger.retained_row_bytes(), bytes);
    assert!(bytes <= 4 * 16, "partial baseline retained {bytes} bytes");
}

/// Dirty-only invalidation must change the stamp despite equal content. A later content
/// write must survive a stale receipt even when the producer has cleared its dirty bits.
#[test]
fn damage_stamp_size_distinguishes_both_counters_and_rejects_stale_receipts() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let fresh = source.publish();
    present(&mut ledger, &fresh, AckRows::All, &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));

    source.grid().mark_all_dirty();
    let invalidated = source.publish();
    assert_eq!(invalidated.payload.grid.content_seq(), fresh.payload.grid.content_seq());
    assert!(start(&mut ledger, &invalidated).damage.iter().eq(0..4));
    present(&mut ledger, &invalidated, AckRows::All, &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    let stale = start(&mut ledger, &invalidated);
    assert!(stale.damage.is_empty());

    source.grid().row_mut(2)[0].ch = 'x';
    source.grid().clear_dirty();
    let changed = source.publish();
    let current = start(&mut ledger, &changed);
    assert!(current.damage.iter().eq([2]));
    assert_eq!(
        ledger.settle(
            stale,
            &invalidated,
            FrameSettlement::Presented,
            receipt(&invalidated, AckRows::All),
            &pending,
        ),
        ReceiptCoverage::Rejected
    );
    assert!(!pending.has_pending());
    assert_eq!(
        ledger.settle(
            current,
            &changed,
            FrameSettlement::Presented,
            receipt(&changed, subset(&[2])),
            &pending,
        ),
        ReceiptCoverage::Complete { output_generation: changed.output_generation }
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert!(start(&mut ledger, &changed).damage.is_empty());

    // Equalize the dirty stamps across rows so only content distinguishes the edited row.
    source.grid().mark_all_dirty();
    let uniform = source.publish();
    let grid = &uniform.payload.grid;
    assert_eq!(grid.slot_dirty_stamp(0), grid.slot_dirty_stamp(2));
    assert_ne!(grid.row_content_seq_at_abs(0), grid.row_content_seq_at_abs(2));
    let mut stamps = live_stamps(grid);
    let first = stamps.next().unwrap().unwrap();
    let edited = stamps.nth(1).unwrap().unwrap();
    assert!(first != edited);
}
