//! Generation-qualified receipt binding and held-grid acknowledgement.

use super::*;
use crate::app::redraw::RETAINED_PANES;

/// Drop every parser binding on consumption or replacement. Only bounded empty storage survives.
fn clear_pending(pending: &mut Vec<AckTicket>) {
    if pending.capacity() > RETAINED_PANES {
        *pending = Vec::new();
    } else {
        // When: pending fits the idle budget, keep its allocation for the next presentation.
        pending.clear();
    }
}

impl VisibleFrameSources {
    /// Bind a standalone batch for tests that need owned tickets outside a window.
    #[cfg(test)]
    pub(in crate::app) fn bind(&self, receipts: Vec<AckReceipt>) -> Vec<AckTicket> {
        let mut pending = Vec::new();
        self.store_presented(&mut pending, receipts);
        pending
    }

    /// Store a frame's receipts as the window's pending set. Receipts are non-empty only for a
    /// presented frame, which replaces the set; any other outcome leaves the set unchanged.
    pub(in crate::app) fn store_presented(
        &self,
        pending: &mut Vec<AckTicket>,
        receipts: Vec<AckReceipt>,
    ) {
        if receipts.is_empty() {
            // When: `receipts` is empty the frame did not present, so the pending set stays as it was.
            return;
        }
        clear_pending(pending);
        // Exact growth keeps small splits within the idle limit. Only matching receipts
        // may grow storage beyond it, never an unchecked batch length.
        pending.reserve_exact(receipts.len().min(self.entries.len()).min(RETAINED_PANES));
        pending.extend(receipts.into_iter().filter_map(|receipt| {
            let entry =
                self.entries.get(receipt.index).filter(|entry| entry.id == receipt.pane_id)?;
            Some(AckTicket { receipt, parser: Arc::downgrade(&entry.parser) })
        }));
    }

    /// Reconcile the viewports, then, only when that succeeds, apply `window`'s pending receipts to
    /// the held grids and empty the set. A failed reconciliation returns before any receipt is
    /// touched, so the set and every grid's dirt stay for the next successful collection.
    pub(in crate::app) fn reconcile_and_apply_receipts(
        &self,
        window: &mut WindowState,
        guards: &mut ParserGuards<'_>,
    ) -> Result<FrameViewports, FrameUnavailable> {
        window.validate_thumb();
        let mut viewports = self.reconcile_viewports(&mut window.panes, guards)?;
        window.finish_thumb_frame(guards, self.active_id(), &mut viewports);
        let pending = &mut window.pending_receipts;
        let dropped = pending.iter().filter(|ticket| !apply_ticket(ticket, guards)).count();
        clear_pending(pending);
        if dropped > 0 {
            if let Some(counters) = window.redraw.frame_counters.as_deref_mut() {
                counters.dirt_ack_dropped += dropped as u64;
            }
        }
        Ok(viewports)
    }
}

/// Apply one pending ticket through the guard the collection already holds; returns whether it
/// cleared. It is live only when a guard holds its pane and that guard's parser is the ticket's.
pub(in crate::app) fn apply_ticket(ticket: &AckTicket, guards: &mut ParserGuards<'_>) -> bool {
    let matches_pane = |pane_id: u64| {
        #[cfg(test)]
        visible_frame_receipts_tests::ID_CHECKS.with(|checks| checks.set(checks.get() + 1));
        pane_id == ticket.receipt.pane_id
    };
    // Layout validation makes pane IDs unique, so a matching slot is conclusive.
    let index = ticket.receipt.index;
    let (_, parser, _) = if guards.get(index).is_some_and(|entry| matches_pane(entry.0)) {
        &mut guards[index]
    } else if let Some(held) = guards.iter_mut().find(|entry| matches_pane(entry.0)) {
        // When: a split or zoom moved the pane, its held guard can still match the ticket.
        held
    } else {
        // When: no held guard has the receipt's `pane_id` (switched away, removed or moved), its dirt stays.
        return false;
    };
    if !std::ptr::eq(MutexGuard::mutex(parser), ticket.parser.as_ptr()) {
        // When: the id now names another parser, the receipt describes a pane that no longer exists.
        return false;
    }
    ticket.receipt.try_apply(parser.grid_mut())
}

#[cfg(test)]
#[path = "visible_frame_receipts_tests.rs"]
mod visible_frame_receipts_tests;
