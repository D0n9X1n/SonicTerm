use super::{BroadcastScope, BroadcastState, PaneTree, TabState};
use crate::lib_tests::CountAllocations;
use sonicterm_cfg::keymap::Direction;
use sonicterm_ui::broadcast::receiving_panes;
use std::collections::BTreeSet;

/// Keep tree construction and assertions outside the per-thread allocation count.
fn measured(build: impl FnOnce() -> BTreeSet<u64>) -> (BTreeSet<u64>, u64) {
    let counter = CountAllocations::start();
    (std::hint::black_box(build()), counter.count())
}

/// Both APIs may allocate the destination set, not a tab iterator or leaf vectors. The fixed
/// source is not the zoomed pane; its hidden sibling remains eligible even on an inactive tab.
#[test]
fn broadcast_receivers_allocate_only_the_destination_set() {
    use BroadcastScope::{AllTabs, Tab};
    let source_pane = 9;
    let mut first = PaneTree::leaf(8);
    assert!(first.split(8, Direction::Right, 2));
    let mut second = PaneTree::leaf(source_pane);
    assert!(second.split(source_pane, Direction::Down, 4));
    assert!(second.split(4, Direction::Right, 7));
    assert!(second.toggle_zoom(4));
    let tabs = [
        TabState::new(first, 8),
        TabState::new(second, 4),
        TabState::new(PaneTree::leaf(source_pane), source_pane),
        TabState::new(PaneTree::leaf(2), 2),
    ];
    assert_eq!(measured(|| BroadcastState::Off.receiving_panes(&tabs, 1)), (BTreeSet::new(), 0));

    // Insert in traversal order, including the repeated ID. Bulk collection can allocate
    // differently, and the output must be sorted and deduplicated regardless of visit order.
    let all = &[8, 2, 4, 7, 2][..];
    let cases = [
        (Tab, 0, &[8, 2][..]),
        (Tab, 1, &[4, 7]),
        (Tab, 2, &[]),
        (Tab, usize::MAX, &[]),
        (AllTabs, 0, all),
        (AllTabs, 1, all),
        (AllTabs, usize::MAX, all),
    ];
    let costs = cases.map(|(scope, index, visited)| {
        let (expected, budget) = measured(|| {
            let mut set = BTreeSet::new();
            for &pane in visited {
                set.insert(pane);
            }
            set
        });
        assert_eq!(budget > 0, !visited.is_empty());
        let state = BroadcastState::On { scope, source_pane };
        let (direct, plain) = measured(|| receiving_panes(&tabs, scope, source_pane, index));
        let (armed, wrapped) = measured(|| state.receiving_panes(&tabs, index));
        assert_eq!(direct, expected, "{scope:?} index {index}");
        assert_eq!(armed, expected, "{scope:?} index {index}");
        (budget, plain, wrapped)
    });
    assert!(
        costs.iter().all(|&(set, plain, wrapped)| (plain, wrapped) == (set, set)),
        "allocations (set, direct, armed) in fixture order: {costs:?}"
    );
}
