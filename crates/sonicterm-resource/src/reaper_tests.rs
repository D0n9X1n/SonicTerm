use super::test_support::*;
use super::*;
use crate::{cancel::CancelSource, clock::TestClock};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn zero_ceiling_limits_are_rejected() {
    assert!(ReaperLimits::new(0, 1, 1).is_none());
    assert!(ReaperLimits::new(1, 0, 1).is_none());
    assert!(ReaperLimits::new(1, 1, 0).is_none());
    assert!(ReaperLimits::new(1, 1, 1).is_some());
}

#[test]
fn queue_full_refuses_admission_and_leaves_the_caller_owning_its_work() {
    let clock = TestClock::new();
    let supervisor = supervisor(&clock);
    let first = supervisor.try_reserve_slot().expect("first slot");
    let second = supervisor.try_reserve_slot().expect("second slot");
    // Ceiling is 2. The third caller must be refused, not silently queued.
    assert_eq!(supervisor.try_reserve_slot().unwrap_err(), ReapAdmission::QueueFull);
    assert!(!ReapAdmission::QueueFull.admits());
    // Dropping an unused slot returns capacity, which is what makes the
    // synchronous-completion fallback safe.
    drop(first);
    let third = supervisor.try_reserve_slot().expect("slot freed by drop");
    drop(second);
    drop(third);
    assert_eq!(supervisor.live_tasks(), 0);
}

/// A unit reserves one task and every native-handle permit atomically; partial capacity never consumes a task slot.
#[test]
fn unit_reservation_claims_task_and_handles_atomically() {
    let supervisor =
        ReaperSupervisor::new(ReaperLimits::new(2, 5, 15).unwrap(), Arc::new(TestClock::new()));
    let demand = ReapUnitDemand { helpers: 5, handles: 8 };
    let first = supervisor.try_reserve_unit(demand).expect("first whole unit");
    assert_eq!((supervisor.live_tasks(), supervisor.live_handles()), (1, 8));
    assert_eq!(supervisor.try_reserve_unit(demand).err(), Some(ReapAdmission::QueueFull));
    assert_eq!(
        (supervisor.live_tasks(), supervisor.live_handles()),
        (1, 8),
        "refused unit leaves both axes intact"
    );
    let (slot, mut handles) = first.into_parts();
    drop(handles.pop());
    assert_eq!(supervisor.live_handles(), 7, "each closed native can return its own permit");
    let second =
        supervisor.try_reserve_unit(demand).expect("all handles now fit alongside the first task");
    assert_eq!((supervisor.live_tasks(), supervisor.live_handles()), (2, 15));
    drop(second);
    drop(slot);
    assert_eq!(
        (supervisor.live_tasks(), supervisor.live_handles()),
        (0, 7),
        "native custody outlives an unused task slot"
    );
    drop(handles);
    assert_eq!(supervisor.live_handles(), 0);
}

/// A host unit that cannot ever fit is distinguished from transient saturation before any permit is issued.
#[test]
fn unit_below_minimum_capacity_never_claims_permits() {
    let demand = ReapUnitDemand { helpers: 5, handles: 8 };
    for limits in [ReaperLimits::new(1, 4, 8).unwrap(), ReaperLimits::new(1, 5, 7).unwrap()] {
        let supervisor = ReaperSupervisor::new(limits, Arc::new(TestClock::new()));
        assert_eq!(
            supervisor.try_reserve_unit(demand).err(),
            Some(ReapAdmission::BelowMinimumCapacity)
        );
        assert_eq!(
            (supervisor.live_tasks(), supervisor.live_handles(), supervisor.live_helpers()),
            (0, 0, 0)
        );
    }
    assert!(!ReapAdmission::BelowMinimumCapacity.admits());
}

#[test]
fn a_reserved_slot_transfers_ownership_only_on_enqueue() {
    let clock = TestClock::new();
    let supervisor = supervisor(&clock);
    let completions = Arc::new(AtomicUsize::new(0));
    let slot = supervisor.try_reserve_slot().unwrap();
    assert_eq!(supervisor.live_tasks(), 1, "reservation is accounted before enqueue");
    slot.enqueue(Box::new(ImmediateTask {
        owner: owner(1),
        result: ReapResult::Settled,
        completions: completions.clone(),
    }));
    let cancel = CancelSource::new();
    let progress =
        supervisor.run_until(deadline_from(&clock, Duration::from_secs(1)), &cancel.token());
    assert_eq!(progress.settled, 1);
    assert_eq!(completions.load(Ordering::Relaxed), 1);
    assert_eq!(supervisor.live_tasks(), 0);
}

#[test]
fn shutdown_stops_admission_and_reports_a_clean_exit() {
    let clock = TestClock::new();
    let supervisor = supervisor(&clock);
    let completions = Arc::new(AtomicUsize::new(0));
    supervisor.try_reserve_slot().unwrap().enqueue(Box::new(ImmediateTask {
        owner: owner(6),
        result: ReapResult::Settled,
        completions: completions.clone(),
    }));
    let cancel = CancelSource::new();
    let report =
        supervisor.shutdown(deadline_from(&clock, Duration::from_secs(1)), &cancel.token());
    assert!(report.is_clean(), "{report:?}");
    assert_eq!(report.settled, 1);
    assert!(!supervisor.is_admitting());
    assert_eq!(supervisor.try_reserve_slot().unwrap_err(), ReapAdmission::ShuttingDown);
}

#[test]
fn shutdown_reports_unresolved_owners_rather_than_dropping_them() {
    // Shutdown reports retained custody in both its owner list and live task count.
    let clock = TestClock::new();
    let supervisor = supervisor(&clock);
    let forced = Arc::new(AtomicUsize::new(0));
    supervisor.try_reserve_slot().unwrap().enqueue(Box::new(StuckTask {
        owner: owner(7),
        forced: forced.clone(),
        settles_on_force: false,
    }));
    let cancel = CancelSource::new();
    let report =
        supervisor.shutdown(deadline_from(&clock, Duration::from_secs(1)), &cancel.token());
    assert!(!report.is_clean(), "an unresolved owner must not read as clean");
    assert_eq!(report.unresolved_owners, vec![owner(7)]);
    assert_eq!(report.live_tasks, 1);
    assert_eq!(report.live_helpers, 0);
}

/// The unresolved report names owners, so it is bounded by owner count.
///
/// One entry per unsettled *task* would grow with work rather than with the
/// number of owners in trouble, and the vector is cloned into every shutdown
/// report. Many unsettled tasks from a single owner must produce exactly one
/// entry naming that owner.
#[test]
fn the_unresolved_report_names_each_owner_once() {
    let clock = TestClock::new();
    // Enough task slots to enqueue several unsettled tasks from one owner.
    let supervisor =
        ReaperSupervisor::new(ReaperLimits::new(8, 1, 2).unwrap(), Arc::new(clock.clone()));
    let cancel = CancelSource::new();
    let forced = Arc::new(AtomicUsize::new(0));

    const TASKS: usize = 6;
    for _ in 0..TASKS {
        supervisor.try_reserve_slot().unwrap().enqueue(Box::new(StuckTask {
            owner: owner(11),
            forced: forced.clone(),
            settles_on_force: false,
        }));
    }

    let report =
        supervisor.shutdown(deadline_from(&clock, Duration::from_secs(1)), &cancel.token());

    assert_eq!(
        report.unresolved_owners,
        vec![owner(11)],
        "{TASKS} unsettled tasks from one owner must name that owner once, not {TASKS} times"
    );
}

/// Handle admission stays bounded across balanced reserve/release cycles.
///
/// The property the count exists for: however many times a unit's handle permits are taken and
/// dropped, the ceiling still refuses the one that would exceed it.
#[test]
fn handle_admission_respects_the_ceiling_after_balanced_cycles() {
    let clock = TestClock::new();
    let ceiling = 2;
    // The task ceiling stays out of reach, so only handles can refuse a unit.
    let supervisor = ReaperSupervisor::new(
        ReaperLimits::new(ceiling + 1, 1, ceiling).unwrap(),
        Arc::new(clock.clone()),
    );
    let one_handle = ReapUnitDemand { helpers: 1, handles: 1 };

    for _ in 0..10 {
        drop(supervisor.try_reserve_unit(one_handle).expect("a handle is admitted").into_parts());
        assert_eq!(supervisor.live_handles(), 0);
    }

    let mut held = Vec::new();
    let refusal = loop {
        match supervisor.try_reserve_unit(one_handle) {
            Ok(unit) => held.push(unit),
            Err(refusal) => break refusal,
        }
        assert!(held.len() <= ceiling, "admitted {} handles against {ceiling}", held.len());
    };
    assert_eq!(refusal, ReapAdmission::QueueFull);
    assert_eq!(held.len(), ceiling, "the ceiling must still admit exactly its limit");
    assert_eq!(supervisor.live_handles(), ceiling);
}

/// Settles immediately with a configured disposition.
struct ImmediateTask {
    owner: ResourceOwnerId,
    result: ReapResult,
    completions: Arc<AtomicUsize>,
}

impl ReapTask for ImmediateTask {
    fn owner(&self) -> ResourceOwnerId {
        self.owner
    }
    fn next_action(&mut self, _now: Instant) -> ReapAction {
        ReapAction::Complete(self.result)
    }
    fn on_completion(&mut self, _result: ReapResult) {
        self.completions.fetch_add(1, Ordering::Relaxed);
    }
    fn force_cancel(&mut self) -> CancelOutcome {
        CancelOutcome::Settled
    }
}
