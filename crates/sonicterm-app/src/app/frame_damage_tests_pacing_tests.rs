use super::*;

// With two history slots, only live rows zero and one are visible. Neither holes nor
// extra bits can pace the batch. A history-only view still needs an exact empty mask.
#[test]
fn pinned_pacing_requires_all_visible_damage_and_no_hidden_bits() {
    let mut failures = Vec::new();
    for (history, rows) in [(2, &[][..]), (2, &[0]), (2, &[999]), (2, &[0, 1, 999]), (4, &[0])] {
        let mut source = Source::new();
        source.grid().scroll_up(history);
        let view = source.publish_at(KEY, Some(0));
        let mut ledger = PaneDamage::default();
        present(&mut ledger, &view, subset(rows), &DirtyClearance::default());
        if let Some(generation) = ledger.pinned_generation {
            failures.push((history, rows, generation));
        }
    }
    assert!(failures.is_empty(), "incorrectly paced (history, mask, generation): {failures:?}");
}

// A metadata-only publication still needs a positive live receipt. A single changed
// row can then complete the visible prefix using the other row's presented stamp.
#[test]
fn pinned_pacing_checks_preserved_stamps_and_requires_positive_live_evidence() {
    let mut source = Source::new();
    source.grid().scroll_up(2);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish_at(KEY, Some(0));
    present(&mut ledger, &first, subset(&[0, 1]), &pending);
    assert_eq!(ledger.pinned_generation, Some(first.output_generation));
    let unchanged = source.publish_at(KEY, Some(0));
    assert!(start(&mut ledger, &unchanged).damage.is_empty());
    present(&mut ledger, &unchanged, subset(&[]), &pending);
    assert_ne!(ledger.pinned_generation, Some(unchanged.output_generation));
    source.grid().row_mut(1)[0].ch = 'x';
    let changed = source.publish_at(KEY, Some(0));
    let mut ticket = start(&mut ledger, &changed);
    assert_eq!(ticket.damage, [1].into_iter().collect());
    ticket.damage = RowSet::new();
    let drawn = receipt(&changed, subset(&[1]));
    assert_eq!(
        ledger.settle(ticket, &changed, FrameSettlement::Presented, drawn, &pending),
        ReceiptCoverage::Partial
    );
    assert_eq!(ledger.pinned_generation, Some(changed.output_generation));
}

// Rejected attempts cannot spend a newer batch's pacing credit or erase the prior pin.
#[test]
fn pinned_pacing_preserves_the_last_present_on_rejection() {
    use sonicterm_gpu::core::SurfaceRetryReason;
    let mut source = Source::new();
    source.grid().scroll_up(2);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish_at(KEY, Some(0));
    present(&mut ledger, &first, subset(&[0, 1]), &pending);
    let next = source.publish_at(KEY, Some(1));
    for outcome in [
        FrameSettlement::Settled,
        FrameSettlement::SurfaceRetry(SurfaceRetryReason::Timeout),
        FrameSettlement::Failed,
        FrameSettlement::Presented,
    ] {
        let ticket = start(&mut ledger, &next);
        let mut drawn = receipt(&next, subset(&[0, 1, 2]));
        if outcome == FrameSettlement::Presented {
            drawn.pane_id += 1;
        }
        assert_eq!(
            ledger.settle(ticket, &next, outcome, drawn, &pending),
            ReceiptCoverage::Rejected
        );
        assert_eq!(ledger.pinned_generation, Some(first.output_generation));
    }
    let stale = start(&mut ledger, &next);
    let _current = start(&mut ledger, &next);
    let drawn = receipt(&next, subset(&[0, 1, 2]));
    assert_eq!(
        ledger.settle(stale, &next, FrameSettlement::Presented, drawn, &pending),
        ReceiptCoverage::Rejected
    );
    assert_eq!(ledger.pinned_generation, Some(first.output_generation));
}
