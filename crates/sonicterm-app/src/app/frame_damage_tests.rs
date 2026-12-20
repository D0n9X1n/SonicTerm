use super::*;
use crate::app::pane_publication::{PanePublication, ViewProducer, ViewRequest};
use sonicterm_vt::vt::Parser;
use std::sync::Arc;

const KEY: ViewKey =
    ViewKey { incarnation: 1, owner_epoch: 2, layout_epoch: 3, viewport_write: 4, style_epoch: 5 };
const PANE: PaneId = 11;
const INDEX: usize = 2;

type View = PublishedView<PaneView>;

// Use the production publication path so serials are independent of dirty and output generations.
struct Source {
    parser: Parser,
    pane: PanePublication<PaneView>,
    producer: ViewProducer<PaneView>,
    generation: u64,
}

impl Source {
    fn new() -> Self {
        let (pane, producer) = PanePublication::new();
        Self { parser: Parser::new(Grid::new(8, 4)), pane, producer, generation: 0 }
    }

    fn grid(&mut self) -> &mut Grid {
        self.parser.grid_mut()
    }

    fn publish(&mut self) -> Arc<View> {
        self.publish_at(KEY, None)
    }

    fn publish_at(&mut self, key: ViewKey, top: Option<u64>) -> Arc<View> {
        // Isolate row settlement from optional overlay and recovery scans.
        self.pane.request_viewport(ViewRequest {
            key,
            force_refit: false,
            top,
            anchor: Default::default(),
            overlay: None,
            recovery_marker: None,
        });
        self.generation += 1;
        self.producer.service_viewport(
            self.generation,
            |request| {
                let grid = self.parser.grid_mut().freeze_view(request.top);
                Some(PaneView {
                    facts: self.parser.display_facts(&grid),
                    grid,
                    overlay: None,
                    recovery_proof: None,
                    viewport_top_abs: request.top,
                    viewport_anchor: request.anchor,
                })
            },
            || {},
        );
        self.pane.take_ready(key).unwrap()
    }
}

fn receipt(view: &View, rows: AckRows) -> AckReceipt {
    AckReceipt::from_read(INDEX, PANE, GridRead::Frozen(&view.payload.grid), rows)
}

fn subset(rows: &[usize]) -> AckRows {
    AckRows::Rows(rows.iter().copied().collect())
}

fn start(ledger: &mut PaneDamage, view: &View) -> DamageTicket {
    ledger.begin(INDEX, PANE, view).unwrap()
}

fn present(ledger: &mut PaneDamage, view: &View, rows: AckRows, pending: &DirtyClearance) {
    let ticket = start(ledger, view);
    assert_ne!(
        ledger.settle(ticket, view, FrameSettlement::Presented, receipt(view, rows), pending),
        ReceiptCoverage::Rejected
    );
}

// Keep publication, receipt construction and settlement outside the allocation scope.
fn measured_begin(ledger: &mut PaneDamage, view: &View) -> (DamageTicket, (u64, usize)) {
    let owners = Arc::strong_count(view.request());
    let counter = crate::lib_tests::CountAllocations::start();
    let ticket = start(ledger, view);
    let cost = (counter.count(), counter.peak_bytes());
    drop(counter);
    assert_eq!(Arc::strong_count(view.request()), owners);
    (ticket, cost)
}

// Repeating a fully presented lease needs neither row storage nor a damage mask. Even
// clean attempts supersede older tickets, and only the latest may grant clearance.
#[test]
fn damage_stamps_clean_begin_allocates_nothing_at_each_height() {
    let costs = [4, 128, 256].map(|height| {
        let mut source = Source::new();
        source.parser.resize(8, height);
        let view = source.publish();
        assert_eq!(view.payload.grid.rows(), height);
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        present(&mut ledger, &view, AckRows::All, &pending);
        assert!(pending.apply(KEY, PANE, source.grid()));
        assert_eq!(source.grid().dirty_count(), 0);
        let (prior, first) = measured_begin(&mut ledger, &view);
        let (current, second) = measured_begin(&mut ledger, &view);
        assert!(prior.damage.is_empty() && current.damage.is_empty());
        let drawn = receipt(&view, AckRows::All);
        assert_eq!(
            ledger.settle(prior, &view, FrameSettlement::Presented, drawn.clone(), &pending),
            ReceiptCoverage::Rejected
        );
        assert!(!pending.has_pending());
        assert_eq!(
            ledger.settle(current, &view, FrameSettlement::Presented, drawn, &pending),
            ReceiptCoverage::Complete { output_generation: view.output_generation }
        );
        assert!(pending.apply(KEY, PANE, source.grid()));
        // A new publication with unchanged stamps must not need a same-serial shortcut.
        let next = source.publish();
        assert_ne!(next.serial, view.serial);
        let (fresh, third) = measured_begin(&mut ledger, &next);
        assert!(fresh.damage.is_empty());
        [first, second, third]
    });
    assert_eq!(costs, [[(0, 0); 3]; 3], "begin (allocations, peak bytes) at 4, 128, 256 rows");
}

// A partial redraw preserves earlier stamps across mask words. Only the remaining mask
// may allocate, and only when row 128 forces it to spill.
#[test]
fn damage_stamps_partial_begin_allocates_only_the_remaining_mask() {
    check_partial_begin(128, &[0, 63, 64, 127], &[63, 127]);
    check_partial_begin(129, &[0, 63, 64, 127, 128], &[63, 127, 128]);
}

fn check_partial_begin(height: u16, changed: &[usize], undrawn: &[usize]) {
    let mut source = Source::new();
    source.parser.resize(8, height);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    for &row in changed {
        source.grid().row_mut(u16::try_from(row).unwrap())[0].ch = 'x';
    }
    let edit = source.publish();
    assert_eq!(edit.payload.grid.rows(), height);
    let ticket = start(&mut ledger, &edit);
    assert!(ticket.damage.iter().eq(changed.iter().copied()));
    assert_eq!(
        ledger.settle(
            ticket,
            &edit,
            FrameSettlement::Presented,
            receipt(&edit, subset(&[0, 64])),
            &pending
        ),
        ReceiptCoverage::Partial
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert!(source.grid().dirty_rows().eq(undrawn.iter().copied()));
    let control = crate::lib_tests::CountAllocations::start();
    let expected: RowSet = undrawn.iter().copied().collect();
    let mask_cost = (control.count(), control.peak_bytes());
    drop(control);
    if height == 128 {
        assert_eq!(mask_cost, (0, 0));
    } else {
        assert_eq!(mask_cost.0, 1);
        assert!(mask_cost.1 > 0);
    }
    let (remaining, cost) = measured_begin(&mut ledger, &edit);
    assert_eq!(remaining.damage, expected);
    assert!(remaining.damage.iter().eq(undrawn.iter().copied()));
    // The final row crosses the inline mask boundary at height 129. Its later write
    // must survive settlement against the frozen publication on either storage path.
    let later = height - 1;
    source.grid().row_mut(later)[0].ch = 'y';
    assert_eq!(
        ledger.settle(
            remaining,
            &edit,
            FrameSettlement::Presented,
            receipt(&edit, AckRows::Rows(expected)),
            &pending
        ),
        ReceiptCoverage::Complete { output_generation: edit.output_generation }
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert!(source.grid().dirty_rows().eq([usize::from(later)]));
    assert!(start(&mut ledger, &source.publish()).damage.iter().eq([usize::from(later)]));
    assert_eq!(cost, mask_cost);
}

// A pin can display only a live prefix or none at all. Clean retries cannot credit hidden
// rows, and an outstanding ticket must not keep the publication alive.
#[test]
fn damage_stamps_clean_pins_keep_no_row_buffer_or_publication_owner() {
    let costs = [2, 4].map(|history| {
        let mut source = Source::new();
        source.grid().scroll_up(history);
        let view = source.publish_at(KEY, Some(0));
        let mut ledger = PaneDamage::default();
        let pending = DirtyClearance::default();
        let live = usize::from(4 - history);
        let initial = start(&mut ledger, &view);
        assert!(initial.damage.iter().eq(0..live));
        assert_eq!(
            ledger.settle(
                initial,
                &view,
                FrameSettlement::Presented,
                receipt(&view, AckRows::All),
                &pending
            ),
            ReceiptCoverage::Partial
        );
        assert_eq!(pending.apply(KEY, PANE, source.grid()), live != 0);
        assert!(source.grid().dirty_rows().eq(live..4));
        let (ticket, cost) = measured_begin(&mut ledger, &view);
        assert!(ticket.damage.is_empty());
        // A full redraw of a clean pin still acknowledges only the displayed live prefix.
        let drawn = receipt(&view, AckRows::All);
        assert_eq!(
            ledger.settle(ticket, &view, FrameSettlement::Presented, drawn, &pending),
            ReceiptCoverage::Partial
        );
        assert_eq!(pending.has_pending(), live != 0);
        assert_eq!(pending.apply(KEY, PANE, source.grid()), live != 0);
        assert!(source.grid().dirty_rows().eq(live..4));
        assert!(!pending.has_pending());

        let outstanding = start(&mut ledger, &view);
        assert!(outstanding.damage.is_empty());
        let weak = Arc::downgrade(&view);
        source.pane.deactivate();
        drop(view);
        assert!(weak.upgrade().is_none());
        drop(outstanding);
        cost
    });
    assert_eq!(costs, [(0, 0); 2]);
}

// Both receipts retire legitimate rows, but only the second closes the last gap on this
// publication. A caller must distinguish partial acceptance from complete live coverage.
#[test]
fn receipt_coverage_distinguishes_disjoint_partial_and_finishing_masks() {
    let mut source = Source::new();
    let view = source.publish();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = start(&mut ledger, &view);
    let partial = ledger.settle(
        first,
        &view,
        FrameSettlement::Presented,
        receipt(&view, subset(&[1, 3])),
        &pending,
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [0, 2]);
    let second = start(&mut ledger, &view);
    assert_eq!(second.damage, [0, 2].into_iter().collect());
    let finished = ledger.settle(
        second,
        &view,
        FrameSettlement::Presented,
        receipt(&view, subset(&[0, 2])),
        &pending,
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_count(), 0);
    assert_eq!(partial, ReceiptCoverage::Partial);
    assert_eq!(finished, ReceiptCoverage::Complete { output_generation: view.output_generation });
}

// Even a broad receipt over a pin cannot represent hidden live rows. History-only plans
// can issue an empty mask; that is not positive evidence for the pane's output.
#[test]
fn receipt_coverage_distinguishes_pins_and_empty_masks_from_a_live_presentation() {
    let mut source = Source::new();
    source.grid().scroll_up(2);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let mut settle = |view: &View, rows| {
        let ticket = start(&mut ledger, view);
        ledger.settle(ticket, view, FrameSettlement::Presented, receipt(view, rows), &pending)
    };
    let pinned = source.publish_at(KEY, Some(0));
    let prefix = settle(&pinned, subset(&[0, 1]));
    let broad = settle(&pinned, AckRows::All);
    source.grid().scroll_up(2);
    let history = source.publish_at(KEY, Some(0));
    let empty = settle(&history, subset(&[]));
    let live = source.publish();
    let complete = settle(&live, AckRows::All);
    assert_eq!(prefix, ReceiptCoverage::Partial);
    assert_eq!(broad, ReceiptCoverage::Partial);
    assert_eq!(empty, ReceiptCoverage::Partial);
    assert_eq!(complete, ReceiptCoverage::Complete { output_generation: live.output_generation });
}

// A mask must describe exactly the outstanding rows, not just have a plausible length. In
// particular an extraneous out-of-range bit cannot turn an otherwise valid mask into proof.
#[test]
fn receipt_coverage_distinguishes_wrong_empty_and_out_of_range_masks() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish();
    let initial = start(&mut ledger, &first);
    let complete = ledger.settle(
        initial,
        &first,
        FrameSettlement::Presented,
        receipt(&first, AckRows::All),
        &pending,
    );
    assert_eq!(complete, ReceiptCoverage::Complete { output_generation: first.output_generation });
    assert!(pending.apply(KEY, PANE, source.grid()));
    source.grid().row_mut(1)[0].ch = 'y';
    let next = source.publish();
    for mask in [&[][..], &[2], &[4, 65], &[1, 65]] {
        let ticket = start(&mut ledger, &next);
        assert_eq!(ticket.damage, [1].into_iter().collect());
        let result = ledger.settle(
            ticket,
            &next,
            FrameSettlement::Presented,
            receipt(&next, subset(mask)),
            &pending,
        );
        assert_eq!(result, ReceiptCoverage::Partial, "mask {mask:?}");
    }
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_count(), 0);
}

// Preserved slots require no second draw, but a metadata-only publication still needs a
// positive receipt. A mask claiming a clean slot is not a renderer-issued dirty-row mask.
#[test]
fn receipt_coverage_requires_evidence_for_unchanged_rows() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    let unchanged = source.publish();
    for rows in [subset(&[]), subset(&[1])] {
        let ticket = start(&mut ledger, &unchanged);
        assert!(ticket.damage.is_empty());
        assert_eq!(
            ledger.settle(
                ticket,
                &unchanged,
                FrameSettlement::Presented,
                receipt(&unchanged, rows),
                &pending
            ),
            ReceiptCoverage::Partial
        );
    }
    let ticket = start(&mut ledger, &unchanged);
    assert_eq!(
        ledger.settle(
            ticket,
            &unchanged,
            FrameSettlement::Presented,
            receipt(&unchanged, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Complete { output_generation: unchanged.output_generation }
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    source.grid().row_mut(2)[0].ch = 'x';
    let edit = source.publish();
    let ticket = start(&mut ledger, &edit);
    assert_eq!(ticket.damage, [2].into_iter().collect());
    assert_eq!(
        ledger.settle(
            ticket,
            &edit,
            FrameSettlement::Presented,
            receipt(&edit, subset(&[2])),
            &pending
        ),
        ReceiptCoverage::Complete { output_generation: edit.output_generation }
    );
    let batch = pending.take().unwrap();
    assert_eq!(
        batch.rows.as_ref(),
        &[None, None, Some(edit.payload.grid.dirty_generation()), None]
    );
}

// The assembly mask is accessible to the app. Even if it was narrowed before lending,
// an equally narrow receipt cannot prove that missing rows were already on screen.
#[test]
fn receipt_coverage_checks_preserved_stamps_independently_of_the_lent_mask() {
    let mut source = Source::new();
    let view = source.publish();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let mut ticket = start(&mut ledger, &view);
    ticket.damage = [1].into_iter().collect();
    assert_eq!(
        ledger.settle(
            ticket,
            &view,
            FrameSettlement::Presented,
            receipt(&view, subset(&[1])),
            &pending
        ),
        ReceiptCoverage::Partial
    );
    assert_eq!(start(&mut ledger, &view).damage, [0, 2, 3].into_iter().collect());
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [0, 2, 3]);
}

// A worker edit during presentation must survive even when the grid started with zero stamps.
#[test]
fn older_receipt_cannot_clear_later_dirt_on_the_same_row() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let view = source.publish();
    let ticket = start(&mut ledger, &view);
    source.grid().row_mut(1)[0].ch = 'x';
    assert_eq!(
        ledger.settle(
            ticket,
            &view,
            FrameSettlement::Presented,
            receipt(&view, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [1]);
    assert!(!pending.apply(KEY, PANE, source.grid()));
    assert_eq!(start(&mut ledger, &source.publish()).damage, [1].into_iter().collect());
}

// Slot two represents live row zero. A full mask cannot authorize hidden dirt even by mistake.
#[test]
fn pinned_history_never_clears_hidden_live_rows() {
    let mut source = Source::new();
    source.grid().scroll_up(2);
    let view = source.publish_at(KEY, Some(0));
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &view, subset(&[0]), &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(start(&mut ledger, &view).damage, [1].into_iter().collect());
    present(&mut ledger, &view, AckRows::All, &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [2, 3]);
    assert!(start(&mut ledger, &view).damage.is_empty());
    let bottom = source.publish_at(ViewKey { viewport_write: 5, ..KEY }, None);
    assert_eq!(start(&mut ledger, &bottom).damage, (0..4).collect());
}

// Neither a rejected intermediate frame nor a clean bit from the producer proves presentation.
#[test]
fn rejected_and_skipped_views_leave_damage_against_the_presented_slots() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    source.grid().row_mut(1)[0].ch = 'x';
    let skipped = source.publish();
    let abandoned = start(&mut ledger, &skipped);
    source.grid().row_mut(3)[0].ch = 'y';
    source.grid().clear_dirty();
    let latest = source.publish();
    assert_eq!(start(&mut ledger, &latest).damage, [1, 3].into_iter().collect());
    assert_eq!(
        ledger.settle(
            abandoned,
            &skipped,
            FrameSettlement::Presented,
            receipt(&skipped, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Rejected
    );
    assert!(ledger.begin(INDEX, PANE, &skipped).is_none());
    present(&mut ledger, &latest, subset(&[3]), &pending);
    assert_eq!(start(&mut ledger, &latest).damage, [1].into_iter().collect());
}

// Fresh output metadata must not resurrect already presented dirty bits on an immutable grid.
#[test]
fn metadata_only_publication_and_dirty_only_invalidation_are_distinct() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish();
    present(&mut ledger, &first, AckRows::All, &pending);
    let next = source.publish();
    assert_ne!(first.serial, next.serial);
    assert_ne!(first.output_generation, next.output_generation);
    assert_eq!(first.payload.grid.revision(), next.payload.grid.revision());
    assert!(start(&mut ledger, &next).damage.is_empty());
    source.grid().mark_all_dirty();
    let dirty = source.publish();
    assert_eq!(next.payload.grid.revision(), dirty.payload.grid.revision());
    assert_eq!(start(&mut ledger, &dirty).damage, (0..4).collect());
}

// Identical receipt fields do not authorize a superseded attempt, publication, or current owner.
#[test]
fn attempt_serial_and_owner_must_all_match() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish();
    let old = start(&mut ledger, &first);
    let current = start(&mut ledger, &first);
    assert_eq!(
        ledger.settle(
            old,
            &first,
            FrameSettlement::Presented,
            receipt(&first, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Rejected
    );
    assert_eq!(
        ledger.settle(
            current,
            &first,
            FrameSettlement::Presented,
            receipt(&first, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Complete { output_generation: first.output_generation }
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    let stale = start(&mut ledger, &first);
    let metadata = source.publish();
    assert_eq!(
        ledger.settle(
            stale,
            &metadata,
            FrameSettlement::Presented,
            receipt(&first, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Rejected
    );
    let stale = start(&mut ledger, &metadata);
    source.generation -= 1;
    let moved = source.publish_at(ViewKey { owner_epoch: 9, ..KEY }, None);
    assert_eq!(moved.output_generation, metadata.output_generation);
    assert_eq!(
        ledger.settle(
            stale,
            &moved,
            FrameSettlement::Presented,
            receipt(&metadata, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Rejected
    );
    assert!(!pending.apply(KEY, PANE, source.grid()));
    assert_eq!(start(&mut ledger, &moved).damage, (0..4).collect());
}

// A newer serial cannot cross pane or incarnation boundaries, or rewind the output generation.
#[test]
fn newer_publications_must_follow_the_same_pane_incarnation_and_output() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    source.generation = 1;
    let first = source.publish();
    start(&mut ledger, &first);

    // The producer allows a generation reset across incarnations. Switch back without admitting
    // the intervening view so the ledger sees a regression with the original key and pane.
    source.generation = 1;
    let other = source.publish_at(ViewKey { incarnation: KEY.incarnation + 1, ..KEY }, None);
    assert!(other.serial > first.serial);
    assert_eq!(other.output_generation, first.output_generation);
    assert!(ledger.begin(INDEX, PANE, &other).is_none());
    source.generation = 0;
    let regressed = source.publish();
    assert!(regressed.serial > first.serial);
    assert!(regressed.output_generation < first.output_generation);
    assert!(ledger.begin(INDEX, PANE, &regressed).is_none());

    // Equal output is legal for a newer serial. Change only the pane on that exact publication.
    let current = source.publish();
    assert!(current.serial > first.serial);
    assert_eq!(current.output_generation, first.output_generation);
    assert!(ledger.begin(INDEX, PANE + 1, &current).is_none());
    assert!(ledger.begin(INDEX, PANE, &current).is_some());
}

// Zoom and restore move the exact same committed Arc between slots. A pending receipt at the
// former slot must be revoked without requiring the worker to republish unchanged content.
#[test]
fn reorder_of_one_publication_changes_damage_and_revokes_the_old_attempt() {
    let mut source = Source::new();
    let view = source.publish();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let at = |index| AckReceipt { index, ..receipt(&view, AckRows::All) };
    let initial = ledger.begin(1, PANE, &view).unwrap();
    assert_eq!(
        ledger.settle(initial, &view, FrameSettlement::Presented, at(1), &pending),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    let old = ledger.begin(1, PANE, &view).unwrap();
    assert!(old.damage.is_empty());
    assert!(ledger.begin(0, PANE + 1, &view).is_none());
    let zoom = ledger.begin(0, PANE, &view).expect("same view at new index");
    assert_eq!(zoom.damage, (0..4).collect());
    assert_eq!(
        ledger.settle(old, &view, FrameSettlement::Presented, at(1), &pending),
        ReceiptCoverage::Rejected
    );
    assert_eq!(
        ledger.settle(zoom, &view, FrameSettlement::Presented, at(1), &pending),
        ReceiptCoverage::Rejected
    );
    let retry = ledger.begin(0, PANE, &view).unwrap();
    assert_eq!(
        ledger.settle(retry, &view, FrameSettlement::Presented, at(0), &pending),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
    assert!(ledger.begin(0, PANE, &view).unwrap().damage.is_empty());
    let restored = ledger.begin(1, PANE, &view).unwrap();
    assert_eq!(restored.damage, (0..4).collect());
    assert_eq!(
        ledger.settle(restored, &view, FrameSettlement::Presented, at(1), &pending),
        ReceiptCoverage::Complete { output_generation: view.output_generation }
    );
}

// Forge one field at a time in a unique unpublished copy to isolate the serial collision guard.
#[test]
fn a_slot_change_does_not_authorize_changed_content_or_owner_at_the_same_serial() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let view = source.publish();
    start(&mut ledger, &view);
    let mut moved = source.publish_at(ViewKey { owner_epoch: 3, ..KEY }, None);
    source.pane.deactivate();
    let moved = Arc::get_mut(&mut moved).unwrap();
    moved.serial = view.serial;
    moved.output_generation = view.output_generation;
    assert!(ledger.begin(0, PANE, moved).is_none());
    source.grid().row_mut(0)[0].ch = 'x';
    let mut changed = source.publish();
    source.pane.deactivate();
    let changed = Arc::get_mut(&mut changed).unwrap();
    changed.serial = view.serial;
    changed.output_generation = view.output_generation;
    assert!(ledger.begin(0, PANE, changed).is_none());
}

// Simulate a replay inside the module: a second receipt cannot extend a partial acknowledgement.
#[test]
fn a_presented_attempt_cannot_be_spent_twice() {
    let mut source = Source::new();
    let view = source.publish();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let ticket = start(&mut ledger, &view);
    let replay = DamageTicket {
        attempt: ticket.attempt,
        publication: ticket.publication,
        request: ticket.request.clone(),
        damage: ticket.damage.clone(),
    };
    assert_eq!(
        ledger.settle(
            ticket,
            &view,
            FrameSettlement::Presented,
            receipt(&view, subset(&[1])),
            &pending
        ),
        ReceiptCoverage::Partial
    );
    assert_eq!(
        ledger.settle(
            replay,
            &view,
            FrameSettlement::Presented,
            receipt(&view, AckRows::All),
            &pending
        ),
        ReceiptCoverage::Rejected
    );
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [0, 2, 3]);
}

#[cfg(test)]
#[path = "frame_damage_tests_pacing_tests.rs"]
mod pacing_tests;

// A viewport wholly in history has no live rows to clear, even after evicting its first line.
#[test]
fn history_only_presentations_cannot_settle_unseen_dirt() {
    let mut source = Source::new();
    source.grid().set_scrollback_limit(4);
    source.grid().scroll_up(4);
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish_at(KEY, Some(0));
    assert!(start(&mut ledger, &first).damage.is_empty());
    present(&mut ledger, &first, subset(&[]), &pending);
    source.grid().scroll_up(1);
    let next = source.publish_at(KEY, Some(0));
    assert_ne!(first.payload.grid.scrollback_evicted(), next.payload.grid.scrollback_evicted());
    present(&mut ledger, &next, AckRows::All, &pending);
    assert!(!pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_count(), 4);
    assert_eq!(start(&mut ledger, &source.publish()).damage, (0..4).collect());
}

// The disposition must be authoritative even when the caller supplies a plausible receipt.
#[test]
fn nonpresentations_cannot_settle_or_release_dirty_rows() {
    let mut source = Source::new();
    let view = source.publish();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    for outcome in [
        FrameSettlement::Cached,
        FrameSettlement::Failed,
        FrameSettlement::Stopped(2),
        FrameSettlement::Settled,
    ] {
        let ticket = start(&mut ledger, &view);
        assert_eq!(
            ledger.settle(ticket, &view, outcome, receipt(&view, AckRows::All), &pending),
            ReceiptCoverage::Rejected
        );
        assert!(!pending.apply(KEY, PANE, source.grid()));
    }
    present(&mut ledger, &view, AckRows::All, &pending);
    assert!(start(&mut ledger, &view).damage.is_empty());
}

// Each receipt coordinate independently protects the pane and the exact frozen structural state.
#[test]
fn invalid_receipt_coordinates_do_not_commit() {
    let mut source = Source::new();
    let view = source.publish();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let valid = receipt(&view, AckRows::All);
    for bad in [
        AckReceipt { index: INDEX + 1, ..valid.clone() },
        AckReceipt { pane_id: PANE + 1, ..valid.clone() },
        AckReceipt { grid_identity: 0, ..valid.clone() },
        AckReceipt { revision: 1, ..valid.clone() },
        AckReceipt { dirty_generation: 1, ..valid.clone() },
        AckReceipt { size_generation: 1, ..valid.clone() },
        AckReceipt { screen_epoch: 1, ..valid.clone() },
    ] {
        let ticket = start(&mut ledger, &view);
        assert_eq!(
            ledger.settle(ticket, &view, FrameSettlement::Presented, bad, &pending),
            ReceiptCoverage::Rejected
        );
        assert!(!pending.apply(KEY, PANE, source.grid()));
    }
    assert_eq!(start(&mut ledger, &view).damage, (0..4).collect());
    present(&mut ledger, &view, AckRows::All, &pending);
}

#[cfg(test)]
#[path = "frame_damage_tests_clearance_tests.rs"]
mod clearance_tests;

#[cfg(test)]
#[path = "frame_damage_tests_stamp_tests.rs"]
mod stamp_tests;

// The producer must not merge distinct receipt ceilings into one pane-wide maximum.
#[test]
fn coalescing_preserves_independent_clearance_ceilings() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    present(&mut ledger, &source.publish(), subset(&[0, 1]), &pending);
    source.grid().row_mut(0)[0].ch = 'x';
    source.grid().row_mut(1)[0].ch = 'y';
    present(&mut ledger, &source.publish(), subset(&[1, 2]), &pending);
    assert!(pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [0, 3]);
    assert_eq!(start(&mut ledger, &source.publish()).damage, [0, 3].into_iter().collect());
}

// Leave a full receipt pending across the transition, then draw only the new bottom row. Check
// the holes directly: a newer dirty stamp alone could hide an incorrectly retained ceiling.
fn check_authority_change(key: ViewKey, change: impl FnOnce(&mut Grid)) {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let first = source.publish();
    present(&mut ledger, &first, AckRows::All, &pending);
    change(source.grid());
    let next = source.publish_at(key, None);
    let grid = &next.payload.grid;
    let prior = &first.payload.grid;
    assert!(
        key != first.key()
            || grid.identity() != prior.identity()
            || grid.size_generation() != prior.size_generation()
            || grid.screen_epoch() != prior.screen_epoch()
    );
    let height = usize::from(grid.rows());
    let bottom = height - 1;
    let ticket = start(&mut ledger, &next);
    assert_eq!(ticket.damage, (0..height).collect());
    assert_eq!(
        ledger.settle(
            ticket,
            &next,
            FrameSettlement::Presented,
            receipt(&next, subset(&[bottom])),
            &pending
        ),
        ReceiptCoverage::Partial
    );

    let presented = ledger.presented.as_ref().unwrap();
    let batch = pending.take().unwrap();
    let authority = presented.projection.authority;
    assert!(batch.authority == authority);
    assert_eq!(authority.key, key);
    assert_eq!(authority.grid_identity, grid.identity());
    assert_eq!(authority.size_generation, grid.size_generation());
    assert_eq!(authority.screen_epoch, grid.screen_epoch());
    assert_eq!(authority.is_alt, grid.is_alt());
    assert_eq!(authority.rows, grid.rows());
    assert_eq!(presented.rows.len(), height);
    assert_eq!(batch.rows.len(), height);
    assert!(presented.rows[..bottom].iter().all(Option::is_none));
    assert!(batch.rows[..bottom].iter().all(Option::is_none));
    assert_eq!(batch.rows[bottom], Some(grid.dirty_generation()));
    batch.restore();
    assert_eq!(start(&mut ledger, &next).damage, (0..bottom).collect());
    assert!(pending.apply(key, PANE, source.grid()));
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), (0..bottom).collect::<Vec<_>>());
    assert!(!pending.apply(key, PANE, source.grid()));
}

// Growing must admit a row beyond the old allocation; shrinking must discard its unused suffix.
#[test]
fn a_height_change_replaces_both_presented_rows_and_pending_ceilings() {
    for height in [6, 2] {
        check_authority_change(KEY, |grid| grid.resize(8, height));
    }
}

// Identical row stamps cannot carry presentation or clearance across an owner or grid replacement.
#[test]
fn a_new_owner_or_same_size_grid_does_not_inherit_acknowledged_rows() {
    check_authority_change(ViewKey { owner_epoch: KEY.owner_epoch + 1, ..KEY }, |_| {});
    check_authority_change(KEY, |grid| *grid = Grid::new(8, 4));
}

// A return to the same dimensions or primary screen must still invalidate the earlier authority.
#[test]
fn screen_switches_and_geometry_round_trips_replace_the_pending_authority() {
    check_authority_change(KEY, Grid::enter_alt_screen);
    check_authority_change(KEY, |grid| {
        grid.enter_alt_screen();
        grid.leave_alt_screen();
    });
    check_authority_change(KEY, |grid| {
        grid.resize(9, 4);
        grid.resize(8, 4);
    });
}

// Ownership, grid replacement, resize and screen round trips revoke even a fully drawn receipt.
#[test]
fn producer_rechecks_authority_before_clearing() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = DirtyClearance::default();
    let view = source.publish();
    for (key, pane) in [(ViewKey { owner_epoch: 8, ..KEY }, PANE), (KEY, PANE + 1)] {
        present(&mut ledger, &view, AckRows::All, &pending);
        assert!(!pending.apply(key, pane, source.grid()));
    }
    present(&mut ledger, &view, AckRows::All, &pending);
    assert!(!pending.apply(KEY, PANE, &mut Grid::new(8, 4)));
    present(&mut ledger, &view, AckRows::All, &pending);
    source.grid().resize(9, 4);
    source.grid().resize(8, 4);
    assert!(!pending.apply(KEY, PANE, source.grid()));
    present(&mut ledger, &source.publish(), AckRows::All, &pending);
    source.grid().enter_alt_screen();
    source.grid().leave_alt_screen();
    assert!(!pending.apply(KEY, PANE, source.grid()));
    assert_eq!(source.grid().dirty_count(), 4);

    // Pause after the worker takes a batch. A same-key reissue queues fresh work before
    // the old drain acquires its grid; it must neither clear nor consume that new mask.
    let old = source.publish();
    present(&mut ledger, &old, AckRows::All, &pending);
    let taken = pending.take().unwrap();
    source.pane.deactivate();
    let next = source.publish();
    let demand = ArcSwapOption::from(Some(Arc::clone(next.request())));
    present(&mut ledger, &next, subset(&[2]), &pending);
    taken.apply_current(&demand, PANE, source.grid());
    assert_eq!(source.grid().dirty_count(), 4);
    pending.take().unwrap().apply_current(&demand, PANE, source.grid());
    assert_eq!(source.grid().dirty_rows().collect::<Vec<_>>(), [0, 1, 3]);
}

// Retaining tickets or pending ceilings must never pin text publications between frames.
#[test]
fn many_presentations_share_only_screen_height_metadata() {
    let mut source = Source::new();
    let mut ledger = PaneDamage::default();
    let pending = Arc::new(DirtyClearance::default());
    for turn in 0..256 {
        source.grid().row_mut(turn % 4)[0].ch = 'x';
        let view = source.publish();
        let weak = Arc::downgrade(&view);
        present(&mut ledger, &view, AckRows::All, &pending);
        assert_eq!(ledger.presented.as_ref().unwrap().rows.len(), 4);
        assert_eq!(pending.pending.load().as_ref().unwrap().rows.len(), 4);
        source.pane.deactivate();
        drop(view);
        assert!(weak.upgrade().is_none());
    }
    let worker = pending.clone();
    std::thread::scope(|scope| {
        let grid = source.grid();
        assert!(scope.spawn(move || worker.apply(KEY, PANE, grid)).join().unwrap());
    });
    assert_eq!(source.grid().dirty_count(), 0);
    assert!(!pending.apply(KEY, PANE, source.grid()));
}
