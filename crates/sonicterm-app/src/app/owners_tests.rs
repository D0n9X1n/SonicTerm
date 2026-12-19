//! Governor owner reconciliation, reattribution and close contracts.

use super::*;
use enum_map::enum_map;

fn test_governor() -> ResourceGovernor {
    ResourceGovernor::new(
        ProcessKind::Gui,
        GovernorLimits {
            process_bytes: usize::MAX,
            class_bytes: enum_map! { _ => usize::MAX },
            class_items: enum_map! { _ => None },
        },
    )
    .unwrap()
}

fn owner_limits() -> OwnerLimits {
    OwnerLimits {
        owner_bytes: usize::MAX,
        class_bytes: enum_map! { _ => usize::MAX },
        class_items: enum_map! { _ => None },
    }
}

/// `close_owner` removes an uncharged owner and returns the governor's refusal for one that still
/// holds a charge, so the caller can log it rather than lose the ledger record silently.
#[test]
fn owner_cleanup_returns_success_and_governor_refusals() {
    let governor = test_governor();
    let clean =
        governor.create_child(governor.root_owner(), OwnerKind::Window, owner_limits()).unwrap();
    close_owner(&governor, clean).unwrap();
    assert!(governor.snapshot(clean).is_err());

    let charged =
        governor.create_child(governor.root_owner(), OwnerKind::Window, owner_limits()).unwrap();
    let reservation = governor
        .try_reserve(
            charged,
            ResourceClass::GridVisible,
            sonicterm_types::ResourceAmount { bytes: 1, items: 1 },
        )
        .unwrap();

    let error = close_owner(&governor, charged).expect_err("live charges must remain observable");
    assert!(
        matches!(error, sonicterm_types::BudgetError::OwnerHasLiveCharges { owner, .. } if owner == charged)
    );
    drop(reservation);
}

/// Registering an ownerless pane allocates a real ledger record. With all parents correct,
/// the same walk must keep every owner and charge without allocating temporary ID lists.
#[test]
fn reattribute_pane_owners_warm_walk_allocates_nothing() {
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    let child = app.__test_seed_child_window(&["one", "two"]);
    let main = app.__test_main_window_id().unwrap();
    // Add main tabs after child registration so the first walk must reconcile them itself.
    let first = app.__test_seed_tab("first");
    let second = app.__test_seed_tab("second");
    assert_eq!(app.__test_pane_owner(main, first), None);
    let count = |app: &mut App| {
        let counter = crate::lib_tests::CountAllocations::start();
        app.reattribute_pane_owners();
        counter.count()
    };
    assert!(count(&mut app) > 0, "the allocator must see cold registration");
    let panes = [
        (main, first),
        (main, second),
        (child, app.registry.windows[&child].tab_states[0].active_pane),
        (child, app.registry.windows[&child].tab_states[1].active_pane),
    ];
    // Charge separately; only the scan's own parent lookups belong in the count.
    app.__test_charge_pane_owners();
    let owners = |app: &App| {
        panes.map(|(window, pane_id)| {
            let parent = app.__test_window_owner(window).unwrap();
            let owner = app.__test_pane_owner(window, pane_id).unwrap();
            let snapshot = app.__test_owner_snapshot(owner).unwrap();
            assert_eq!(snapshot.parent, Some(parent));
            assert!(snapshot.owner_amount.bytes > 0);
            (parent, owner, snapshot.owner_amount)
        })
    };
    let before = owners(&app);
    let epoch = app.__test_governor_snapshot_root().registry_epoch;
    let allocations = count(&mut app);
    assert_eq!(owners(&app), before);
    assert_eq!(app.__test_governor_snapshot_root().registry_epoch, epoch);
    assert_eq!(allocations, 0, "stable pane ownership needs no scratch lists");
}

/// A destination without a governor parent cannot accept a moved pane's charges or register
/// its own unowned pane. Restoring that parent lets one scan do both without losing charges.
#[test]
fn reattribute_pane_owners_skips_unregistered_destination_until_it_has_a_parent() {
    let mut app = App::new(Default::default(), Default::default(), Default::default());
    let moving = app.__test_seed_tab("moving");
    let main = app.__test_main_window_id().unwrap();
    let child = app.__test_seed_child_window(&["resident"]);
    let resident = app.__test_child_active_pane(child).unwrap();
    app.__test_force_retention_sample();
    let source = app.__test_pane_owner(main, moving).unwrap();
    let charges = app.__test_pane_charges(main, moving).unwrap();
    assert!(charges[&ResourceClass::GridVisible].bytes > 0);
    app.release_window_owner(child);
    let total = app.__test_governor_snapshot_root().process_amount;
    assert!(app.__test_move_pane_between_windows(main, child, moving));
    assert_eq!(app.__test_window_owner(child), None);
    assert_eq!(app.__test_pane_owner(child, resident), None);
    assert_eq!(app.__test_pane_owner(child, moving), Some(source));
    assert_eq!(app.__test_owner_snapshot(source).unwrap().parent, app.__test_window_owner(main));
    assert_eq!(app.__test_pane_charges(child, moving).as_ref(), Some(&charges));
    assert_eq!(app.__test_governor_snapshot_root().process_amount, total);

    app.register_window_owner(child);
    let parent = app.__test_window_owner(child).unwrap();
    for pane_id in [moving, resident] {
        let owner = app.__test_pane_owner(child, pane_id).unwrap();
        assert_eq!(app.__test_owner_snapshot(owner).unwrap().parent, Some(parent));
    }
    assert!(!app.__test_owner_is_open(source));
    assert_eq!(app.__test_pane_charges(child, moving), Some(charges));
    assert_eq!(app.__test_governor_snapshot_root().process_amount, total);
}
