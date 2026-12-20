//! A pane's last presented live slots, independent of the producer's current dirty bits.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use arc_swap::ArcSwapOption;
use sonicterm_grid::grid::{Grid, GridView, RowSet};
use sonicterm_render_model::{AckReceipt, AckRows, GridRead, PaneId};

use super::pane_publication::{PaneView, PublishedView, ViewKey, ViewRequest};
use super::redraw::FrameSettlement;

/// Row numbers have meaning only for this owner and this incarnation of its live screen.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Authority {
    key: ViewKey,
    pane_id: PaneId,
    grid_identity: u64,
    screen_epoch: u64,
    size_generation: u64,
    rows: u16,
    cols: u16,
    is_alt: bool,
}

impl Authority {
    fn of(key: ViewKey, pane_id: PaneId, grid: GridRead<'_>) -> Self {
        Self {
            key,
            pane_id,
            grid_identity: grid.identity(),
            screen_epoch: grid.screen_epoch(),
            size_generation: grid.size_generation(),
            rows: grid.rows(),
            cols: grid.cols(),
            is_alt: grid.is_alt(),
        }
    }
}

/// `live_top + row` gives the absolute line; `absolute - top` gives its displayed slot.
/// Eviction can replace every line without changing either coordinate.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Projection {
    authority: Authority,
    index: usize,
    top: u64,
    live_top: u64,
    evicted: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Publication {
    projection: Projection,
    serial: u64,
    output_generation: u64,
    revision: u64,
    dirty_generation: u64,
}

impl Publication {
    fn of(index: usize, pane_id: PaneId, view: &PublishedView<PaneView>) -> Self {
        let grid = &view.payload.grid;
        Self {
            projection: Projection {
                authority: Authority::of(view.key(), pane_id, GridRead::Frozen(grid)),
                index,
                top: grid.view_top_abs(),
                live_top: grid.scrollback_len() as u64,
                evicted: grid.scrollback_evicted(),
            },
            serial: view.serial,
            output_generation: view.output_generation,
            revision: grid.revision(),
            dirty_generation: grid.dirty_generation(),
        }
    }

    fn can_follow(self, mut last: Self) -> bool {
        // Zoom can reorder the same committed view. Normalize only the frame position for
        // eligibility; both the damage baseline and receipt checks still compare exact indices.
        last.projection.index = self.projection.index;
        self == last
            || (self.serial > last.serial
                && self.output_generation >= last.output_generation
                && self.projection.authority.pane_id == last.projection.authority.pane_id
                && self.projection.authority.key.incarnation
                    == last.projection.authority.key.incarnation)
    }

    fn matches(self, receipt: &AckReceipt) -> bool {
        let authority = self.projection.authority;
        receipt.index == self.projection.index
            && receipt.pane_id == authority.pane_id
            && receipt.grid_identity == authority.grid_identity
            && receipt.screen_epoch == authority.screen_epoch
            && receipt.size_generation == authority.size_generation
            && receipt.revision == self.revision
            && receipt.dirty_generation == self.dirty_generation
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RowStamp {
    content: NonZeroU64,
    dirty: u64,
}

impl RowStamp {
    fn new(content: u64, dirty: u64) -> Option<Self> {
        // Grid content uses 63 bits. Offset it so zero denotes a hole in Option<RowStamp>,
        // preserving every dirty bit and rejecting overflow rather than aliasing a valid row.
        Some(Self { content: NonZeroU64::new(content.checked_add(1)?)?, dirty })
    }
}

// A pin hides a suffix of the live screen. Skip history slots so the first stamp is live
// row zero. A missing stamp must reject the attempt, not shift the following row indices.
fn live_stamps(grid: &GridView) -> impl ExactSizeIterator<Item = Option<RowStamp>> + '_ {
    let history = grid.scrollback_len() as u64 - grid.view_top_abs();
    let first_slot = history.min(u64::from(grid.rows())) as u16;
    (first_slot..grid.rows()).map(move |slot| {
        RowStamp::new(
            grid.row_content_seq_at_abs(grid.slot_abs(slot)?)?,
            grid.slot_dirty_stamp(slot)?,
        )
    })
}

struct Presented {
    // Reissuing the same key after a hide must not certify pixels from the withdrawn frame.
    request: Weak<ViewRequest>,
    projection: Projection,
    // Only the live prefix that reached the viewport; a partial presentation can leave holes.
    rows: Box<[Option<RowStamp>]>,
}

/// Evidence for this publication's live grid rows only. It cannot certify pixel coverage,
/// geometry, media or a particular echo, and says nothing about later producer output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(super) enum ReceiptCoverage {
    /// The receipt did not authorize any changes to the ledger or clearance ceilings.
    Rejected,
    /// The receipt was accepted, but its drawn rows do not prove complete live coverage.
    Partial,
    /// Every live row was drawn or preserved with the same presented stamps.
    Complete { output_generation: u64 },
}

/// Owned by one pane on the UI thread. Beginning a newer attempt revokes the earlier ticket.
#[derive(Default)]
pub(super) struct PaneDamage {
    attempt: u64,
    latest: Option<Publication>,
    presented: Option<Presented>,
    /// A presented pin paces its batch once, but cannot acknowledge hidden live rows.
    pub(super) pinned_generation: Option<u64>,
}

/// One assembly's metadata, never an owning reference to the published view or its rows.
pub(super) struct DamageTicket {
    attempt: u64,
    publication: Publication,
    // Serial numbers are local to a producer; an equal key in another mailbox is not a match.
    request: Weak<ViewRequest>,
    /// Live row indices for frame planning, not viewport slot numbers.
    pub(super) damage: RowSet,
}

impl DamageTicket {
    /// Compare a receipt with the submitted grid, not a newer publication waiting for adoption.
    pub(super) fn matches(&self, receipt: &AckReceipt) -> bool {
        self.publication.matches(receipt)
    }
}

impl PaneDamage {
    /// Bytes in the last presented row slice, including slots not yet acknowledged.
    pub(super) fn retained_row_bytes(&self) -> usize {
        self.presented.as_ref().map_or(0, |baseline| std::mem::size_of_val(baseline.rows.as_ref()))
    }

    /// Observe the actual presented slice independently of the pane's retention calculation.
    #[cfg(test)]
    pub(super) fn presented_layout_for_test(&self) -> Option<(usize, usize)> {
        self.presented
            .as_ref()
            .map(|presented| (presented.rows.len(), std::mem::size_of_val(presented.rows.as_ref())))
    }

    /// Check the ledger without revoking a ticket. Frozen views supply every live slot and
    /// stamp by construction, so eligibility needs only the publication metadata.
    pub(super) fn can_begin(
        &self,
        index: usize,
        pane_id: PaneId,
        view: &PublishedView<PaneView>,
    ) -> bool {
        self.accepts(Publication::of(index, pane_id, view))
    }

    fn accepts(&self, publication: Publication) -> bool {
        publication.projection.authority.grid_identity != 0
            && self.latest.is_none_or(|last| publication.can_follow(last))
    }

    /// Compare a committed publication to actual presentation, not to the last attempted view.
    pub(super) fn begin(
        &mut self,
        index: usize,
        pane_id: PaneId,
        view: &PublishedView<PaneView>,
    ) -> Option<DamageTicket> {
        let publication = Publication::of(index, pane_id, view);
        if !self.accepts(publication) {
            // When: a stale or unidentified publication cannot authorize row reuse or a receipt.
            return None;
        }
        let projection = publication.projection;
        let request = Arc::downgrade(view.request());
        let previous = self
            .presented
            .as_ref()
            .filter(|last| last.projection == projection && last.request.ptr_eq(&request));
        let mut damage = RowSet::new();
        for (row, stamp) in live_stamps(&view.payload.grid).enumerate() {
            let stamp = stamp?;
            if previous.is_none_or(|last| last.rows[row] != Some(stamp)) {
                damage.insert(row);
            }
        }
        self.attempt = self.attempt.checked_add(1).expect("pane damage attempt exhausted");
        self.latest = Some(publication);
        Some(DamageTicket { attempt: self.attempt, publication, request, damage })
    }

    /// Consume the ticket paired with this renderer call, rechecking the pane's committed view.
    /// A call without a receipt simply drops its ticket. No later call can reuse that ticket.
    pub(super) fn settle(
        &mut self,
        ticket: DamageTicket,
        current: &PublishedView<PaneView>,
        outcome: FrameSettlement,
        receipt: AckReceipt,
        clearance: &DirtyClearance,
    ) -> ReceiptCoverage {
        let publication = ticket.publication;
        if self.attempt != ticket.attempt || self.latest != Some(publication) {
            // When: a stale ticket must not consume the current attempt's one chance to settle.
            return ReceiptCoverage::Rejected;
        }
        // Spend this attempt even on failure. A duplicated receipt cannot extend a partial mask.
        self.attempt = self.attempt.checked_add(1).expect("pane damage attempt exhausted");
        if outcome != FrameSettlement::Presented
            || !publication.matches(&receipt)
            || ticket.request.as_ptr() != Arc::as_ptr(current.request())
            || Publication::of(receipt.index, receipt.pane_id, current) != publication
        {
            // When: only the latest attempt on the still-committed publication can retire damage.
            return ReceiptCoverage::Rejected;
        }
        // The exact immutable publication supplies the same stamps as assembly, independently
        // of any changes the renderer made to the lent damage mask.
        let stamps = live_stamps(&current.payload.grid);
        let live_count = stamps.len();
        let projection = publication.projection;
        let baseline = self
            .presented
            .take()
            .filter(|last| last.projection == projection && last.request.ptr_eq(&ticket.request));
        let mut presented = baseline.unwrap_or_else(|| Presented {
            request: ticket.request.clone(),
            projection,
            rows: vec![None; live_count].into_boxed_slice(),
        });
        // Check visible coverage independently of whether the pin hides a live suffix.
        let mut complete = true;
        let mut drawn_count = 0;
        for (row, stamp) in stamps.enumerate() {
            let Some(stamp) = stamp else {
                // When: a stamp is missing, discard the incomplete baseline and grant no clearance.
                return ReceiptCoverage::Rejected;
            };
            if let AckRows::Rows(mask) = &receipt.rows {
                // When: `mask` names only emitted damage, verify preserved rows against
                // prior presented stamps, not the mask lent to assembly.
                let drawn = mask.contains(row);
                complete &= drawn == (presented.rows[row] != Some(stamp));
                if !drawn {
                    // When: `drawn` is false, neither the stamp nor its clearance ceiling advances.
                    continue;
                }
                drawn_count += 1;
            }
            presented.rows[row] = Some(stamp);
        }
        self.presented = Some(presented);
        if let AckRows::Rows(mask) = &receipt.rows {
            // An empty mask proves a history-only presentation, not a live draw.
            // No bit may name a live row hidden below the viewport.
            complete &= mask.last().map_or(live_count == 0, |highest| highest < live_count);
        }
        let pinned = projection.top < projection.live_top;
        self.pinned_generation = (pinned && complete).then_some(publication.output_generation);
        let generation = receipt.dirty_generation;
        match receipt.rows {
            AckRows::All if live_count > 0 => {
                // A full draw covers the validated live prefix, not rows hidden by a pin.
                clearance.merge(ticket.request, projection.authority, 0..live_count, generation);
            }
            AckRows::Rows(mask) if drawn_count > 0 => {
                // RowSet is ordered, so only the first drawn_count bits name visible rows.
                clearance.merge(
                    ticket.request,
                    projection.authority,
                    mask.iter().take(drawn_count),
                    generation,
                );
            }
            _ => {
                // When: receipt.rows covers no live row, leave any queued clearance untouched.
                return ReceiptCoverage::Partial;
            }
        }
        if complete && !pinned {
            ReceiptCoverage::Complete { output_generation: publication.output_generation }
        } else {
            // When: `pinned` hides live rows or coverage is incomplete, retire only drawn rows.
            ReceiptCoverage::Partial
        }
    }
}

/// Only the UI merges, probes or withdraws. The worker only swaps out the whole batch;
/// neither endpoint keeps an Arc to a batch in the slot.
#[derive(Default)]
pub(super) struct DirtyClearance {
    pending: ArcSwapOption<Ceilings>,
    // A queued replacement and an earlier batch waiting for the parser can coexist.
    row_bytes: AtomicUsize,
}

#[cfg_attr(test, derive(Clone))]
pub(super) struct Ceilings {
    request: Weak<ViewRequest>,
    authority: Authority,
    // Zero is a real generation on a fresh grid, not an empty slot.
    rows: Box<[Option<u64>]>,
}

/// A detached batch keeps its original charge until restored to the slot or released.
/// Borrowing the mailbox keeps its counter alive without a separate heap allocation.
pub(super) struct TakenClearance<'a> {
    owner: &'a DirtyClearance,
    batch: Option<Arc<Ceilings>>,
    bytes: usize,
}

impl TakenClearance<'_> {
    fn restore(mut self) {
        // Only the UI restores. Moving the batch back disarms Drop without changing its charge.
        self.owner.pending.store(self.batch.take());
    }
}

impl std::ops::Deref for TakenClearance<'_> {
    type Target = Ceilings;

    fn deref(&self) -> &Self::Target {
        self.batch.as_deref().expect("only restore consumes the batch")
    }
}

// Lifecycle: TakenClearance releases the detached batch before subtracting its bytes, even on unwind.
impl Drop for TakenClearance<'_> {
    // Ordering: Relaxed updates only the row_bytes gauge; the slot synchronizes batch access.
    fn drop(&mut self) {
        if let Some(batch) = self.batch.take() {
            drop(batch);
            self.owner.row_bytes.fetch_sub(self.bytes, Ordering::Relaxed);
        }
    }
}

impl DirtyClearance {
    /// Bytes in queued and detached ceiling slices, independent of the current grid size.
    // Ordering: Relaxed samples row_bytes without reading or publishing any row contents.
    pub(super) fn retained_row_bytes(&self) -> usize {
        self.row_bytes.load(Ordering::Relaxed)
    }

    // Ordering: Relaxed charges row_bytes before restore publishes the new batch through the slot.
    fn merge(
        &self,
        request: Weak<ViewRequest>,
        authority: Authority,
        acknowledged: impl Iterator<Item = usize>,
        generation: u64,
    ) {
        let mut taken = self
            .take()
            .filter(|batch| batch.request.ptr_eq(&request) && batch.authority == authority)
            .unwrap_or_else(|| {
                let batch = Arc::new(Ceilings {
                    request,
                    authority,
                    rows: vec![None; usize::from(authority.rows)].into_boxed_slice(),
                });
                let bytes = std::mem::size_of_val(batch.rows.as_ref());
                self.row_bytes.fetch_add(bytes, Ordering::Relaxed);
                TakenClearance { owner: self, batch: Some(batch), bytes }
            });
        // The UI's has_pending guard ends before merge. The worker can only swap, never
        // clone the slot, so a successful UI take owns the sole Arc and needs no COW copy.
        let batch = taken.batch.as_mut().and_then(Arc::get_mut).expect("exclusive clearance batch");
        let rows = &mut batch.rows;
        for row in acknowledged {
            rows[row] = Some(rows[row].map_or(generation, |old| old.max(generation)));
        }
        taken.restore();
    }

    /// Transfer only the batch present now. Invalidation must never drain a later receipt.
    pub(super) fn take(&self) -> Option<TakenClearance<'_>> {
        let batch = self.pending.swap(None)?;
        let bytes = std::mem::size_of_val(batch.rows.as_ref());
        Some(TakenClearance { owner: self, batch: Some(batch), bytes })
    }

    /// Empty masks and history-only projections need no idle worker wake.
    pub(super) fn has_pending(&self) -> bool {
        self.pending.load().is_some()
    }

    #[cfg(test)]
    pub(super) fn apply(&self, key: ViewKey, pane_id: PaneId, grid: &mut Grid) -> bool {
        self.take().is_some_and(|batch| batch.apply(key, pane_id, grid))
    }
}

impl Ceilings {
    /// Resolve authority from the mailbox while holding the live parser. If demand changes
    /// during the write, invalidate the whole screen before any reader can observe cleared bits.
    pub(super) fn apply_current(
        &self,
        demand: &ArcSwapOption<ViewRequest>,
        pane_id: PaneId,
        grid: &mut Grid,
    ) {
        let Some(active) = demand.load_full() else {
            // When: demand was withdrawn while waiting for the parser, the batch is obsolete.
            return;
        };
        if self.request.as_ptr() != Arc::as_ptr(&active) || !self.apply(active.key, pane_id, grid) {
            // When: active is a new request or apply rejects the live screen, no bits were cleared.
            return;
        }
        if !demand.load().as_ref().is_some_and(|current| Arc::ptr_eq(current, &active)) {
            grid.mark_all_dirty();
        }
    }

    /// A changed owner or structure discards the batch; later writes survive their row ceilings.
    fn apply(&self, key: ViewKey, pane_id: PaneId, grid: &mut Grid) -> bool {
        if self.authority != Authority::of(key, pane_id, GridRead::Live(grid)) {
            // When: authority no longer names this owner and screen, keep every dirty bit.
            return false;
        }
        // Apply the coalesced ceilings in place without allocating under the parser lock.
        grid.clear_dirty_rows_through_ceilings(&self.rows);
        true
    }
}

#[cfg(test)]
#[path = "frame_damage_tests.rs"]
mod frame_damage_tests;
