use super::*;

#[test]
fn timeout_is_an_outcome_not_a_release() {
    assert!(CancelOutcome::Settled.is_settled());
    assert!(!CancelOutcome::TimedOut.is_settled());
    assert!(!CancelOutcome::Pending.is_settled());
}

#[test]
fn only_settled_or_escalated_reaping_releases_a_charge() {
    // An unsettled task keeps its charge so a leak stays visible instead of
    // being forgiven by a terminal status.
    assert!(ReapResult::Settled.releases_charge());
    assert!(ReapResult::Escalated.releases_charge());
    assert!(!ReapResult::TimedOut.releases_charge());
    assert!(!ReapResult::Failed.releases_charge());
}

#[test]
fn only_a_reserved_slot_admits_a_handoff() {
    // Without a reserved slot the caller keeps ownership; it may not enqueue and
    // walk away.
    assert!(ReapAdmission::Reserved.admits());
    assert!(!ReapAdmission::QueueFull.admits());
    assert!(!ReapAdmission::ShuttingDown.admits());
    assert!(!ReapAdmission::BelowMinimumCapacity.admits());
}
