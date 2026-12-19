use super::super::retention_tests::*;
use super::*;

/// Real owners in both window roles, including a sibling tab in the child's pane map.
/// Start with nonempty history so later growth resizes an existing reservation.
fn charge_fixture() -> (App, [(WindowId, u64); 3]) {
    let mut app = app_with_private_pools();
    let main_pane = app.__test_seed_tab("main");
    let main = app.__test_main_window_id().unwrap();
    let child = app.__test_seed_child_window(&["one", "two"]);
    let panes = [
        (main, main_pane),
        (child, app.registry.windows[&child].tab_states[0].active_pane),
        (child, app.registry.windows[&child].tab_states[1].active_pane),
    ];
    app.reconcile_pane_owners();
    for (window, pane_id) in panes {
        seeded_pane(&app, window, pane_id).parser.lock().grid_mut().scroll_up(1);
    }
    (app, panes)
}

/// Count only the real charging walk. Cold reservations are the positive control; unchanged
/// amounts need no ledger resize work and the walk needs no temporary window or pane ID lists.
#[test]
fn charge_pane_owners_warm_walk_allocates_nothing() {
    let (mut app, panes) = charge_fixture();
    let count = |app: &mut App| {
        let counter = crate::lib_tests::CountAllocations::start();
        app.__test_charge_pane_owners();
        counter.count()
    };
    assert!(count(&mut app) > 0, "opening the first reservations must be observable");
    let before = panes.map(|(window, pane_id)| {
        let charges = app.__test_pane_charges(window, pane_id).unwrap();
        let measured = measure_pane(seeded_pane(&app, window, pane_id)).unwrap();
        assert_eq!(charges[&ResourceClass::GridHistory].items, 1);
        for (class, amount) in seam_classes(&measured) {
            assert_eq!(charges.get(&class).copied().unwrap_or_default(), amount);
        }
        app.registry.pane_mut(pane_id).unwrap().charged_at = None;
        charges
    });
    let allocations = count(&mut app);
    for ((window, pane_id), prior) in panes.into_iter().zip(before) {
        assert!(seeded_pane(&app, window, pane_id).charged_at.is_some(), "skipped {pane_id}");
        assert_eq!(app.__test_pane_charges(window, pane_id), Some(prior));
    }
    assert_eq!(allocations, 0, "unchanged charges across both window roles");
}

/// A busy parser or image store preserves the last complete charge and its freshness stamp.
/// Other panes must resize immediately; the skipped pane catches up on the first free pass.
#[cfg(any(windows, unix))]
#[test]
fn charge_pane_owners_busy_pane_keeps_amounts_and_stamp_until_retry() {
    // Bound a regression that blocks on a resource held by the charging thread itself.
    if crate::app::pty_test_support::isolated() {
        return;
    }
    for hold_parser in [true, false] {
        let (mut app, panes) = charge_fixture();
        app.__test_charge_pane_owners();
        let (child, busy) = panes[1];
        let prior = app.__test_pane_charges(child, busy).unwrap();
        // A distinct sentinel avoids relying on the resolution of consecutive clock reads.
        let stamp = Some(Instant::now() + Duration::from_secs(3600));
        // Distinct amounts expose a walk that charges one pane's measurement to a sibling.
        let expected = [0_usize, 1, 2].map(|index| {
            let (_, pane_id) = panes[index];
            let pane = app.registry.pane_mut(pane_id).unwrap();
            let rows = u16::try_from(index + 1).unwrap();
            pane.charged_at = stamp;
            pane.parser.lock().grid_mut().scroll_up(rows);
            let measured = measure_pane(pane).unwrap();
            assert_eq!(measured.grid_history.items, usize::from(rows) + 1);
            seam_classes(&measured)
        });
        let pane = seeded_pane(&app, child, busy);
        let parser = Arc::clone(&pane.parser);
        let images = Arc::clone(&pane.inline_images);
        let parser_guard = hold_parser.then(|| parser.lock());
        let image_guard = (!hold_parser).then(|| images.lock());
        app.__test_charge_pane_owners();
        assert_eq!(app.__test_pane_charges(child, busy), Some(prior));
        assert_eq!(seeded_pane(&app, child, busy).charged_at, stamp);
        drop((image_guard, parser_guard));
        let check = |app: &App, index: usize| {
            let (window, pane_id) = panes[index];
            let pane = seeded_pane(app, window, pane_id);
            let charges = app.__test_pane_charges(window, pane_id).unwrap();
            for (class, amount) in expected[index] {
                assert_eq!(charges.get(&class).copied().unwrap_or_default(), amount);
            }
            assert!(pane.charged_at.is_some() && pane.charged_at != stamp);
        };
        check(&app, 0);
        check(&app, 2);
        app.__test_charge_pane_owners();
        check(&app, 1);
    }
}
