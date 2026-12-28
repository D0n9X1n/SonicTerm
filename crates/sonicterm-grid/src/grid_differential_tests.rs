//! Any order of output, edits, scrolls and resizes leaves a grid written in runs, with rows pinned
//! and packed along the way, equal to one written a character at a time.
use super::*;
use crate::line::LineStorage;

#[path = "../tests/support/grid_ops.rs"]
mod grid_ops;
use grid_ops::GridPair;

/// Bytes of `slot` counted from its storage, without what the row remembers about its cells.
fn counted_bytes(slot: &RowSlot) -> usize {
    let storage = slot.read().storage();
    storage.approx_capacity_byte_size() + storage.fat_attribute_bytes() + slot.shared_bytes()
}

/// Check every row's remembered facts against its cells, and the ledger against its storage.
fn assert_rows_and_ledger(grid: &Grid, context: &str) {
    for screen in std::iter::once(grid).chain(grid.alt_screen.as_deref()) {
        let live = screen.visible.iter().map(RowSlot::read);
        for (index, line) in live.chain(&screen.scrollback).enumerate() {
            assert!(line.facts_hold(), "{context}: row {index} remembers something untrue");
        }
        assert!(screen.scrollback.totals_match_rows(), "{context}: history totals");
        let totals = screen.scrollback.totals();
        let counted: usize = screen.scrollback.slots().map(counted_bytes).sum();
        assert_eq!(totals.capacity + totals.fat + totals.shared, counted, "{context}: history");
    }
}

/// The scalar grid is the oracle: after each step its live rows forget what they know about their
/// cells, so every later decision there reads the cells themselves.
#[test]
fn random_output_in_runs_equals_the_same_output_in_characters() {
    // Each compact form seen in history, so a change to the mix cannot leave one unexercised.
    let mut forms = [0usize; 5];
    for seed in 1..=40u64 {
        let mut pair = GridPair::new(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        for step in 0..400 {
            pair.step();
            for slot in &mut pair.scalar.visible {
                let _ = slot.edit().as_vec_mut();
            }
            let context = format!("seed {seed} step {step}");
            // History is long and changes little per step, so it is read less often.
            let whole = step % 16 == 15;
            pair.assert_equal(whole, &context);
            for (index, slot) in pair.fast.visible.iter().enumerate() {
                assert!(slot.read().facts_hold(), "{context}: live row {index}");
            }
            if whole {
                assert_rows_and_ledger(&pair.fast, &context);
                assert_rows_and_ledger(&pair.scalar, &context);
                for row in pair.fast.scrollback_iter() {
                    let form = match row.storage() {
                        LineStorage::Flat(_) => 0,
                        LineStorage::Cluster(_) => 1,
                        LineStorage::Trimmed { .. } => 2,
                        LineStorage::Packed { .. } => 3,
                        LineStorage::Colored(_) => 4,
                    };
                    forms[form] += 1;
                }
            }
        }
        pair.release_views();
        pair.assert_equal(true, &format!("seed {seed} without views"));
    }
    assert!(
        forms.iter().all(|rows| *rows > 100),
        "flat, runs, trimmed, packed, colored: {forms:?}"
    );
}
