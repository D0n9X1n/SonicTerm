use super::*;

/// The immediate path must respect both grid bounds and the literal's UTF-8 byte length.
/// A short regex still needs off-loop compilation, even on an otherwise eligible grid.
#[test]
fn history_search_immediate_admission_checks_each_bound() {
    let grid = Grid::new(64, 512);
    let mut field = SearchState::new();
    field.defer_history(true);
    field.set_query("é".repeat(128), &grid);
    assert!(field.immediate_search(&grid));
    assert!(!field.immediate_search(&Grid::new(63, 513)));
    assert!(!field.immediate_search(&Grid::new(65, 512)));
    field.input_str("a", &grid);
    assert!(!field.immediate_search(&grid));
    field.set_query("a", &grid);
    assert!(field.immediate_search(&grid));
    field.toggle_regex(&grid);
    assert!(!field.immediate_search(&grid));
    assert_eq!(field.work().rows_scanned, 0);
}

/// A pending direction cannot wrap within provisional hits. Completion releases only the
/// newest direction once, and a replacement edit must not inherit a queued movement.
#[test]
fn history_search_navigation_waits_for_completion_and_cancels_on_edit() {
    let mut grid = Grid::new(12, 3);
    grid.row_mut(0)[0].ch = 'a';
    let mut field = SearchState::new();
    field.defer_history(true);
    field.set_query("a", &grid);
    field.postpone_navigation(false);
    field.postpone_navigation(true);
    assert_eq!(field.take_navigation(), None);
    assert!(field.navigation_waiting());
    field.complete_small(&grid.freeze_small_search(0).unwrap());
    assert_eq!(field.matches.len(), 1);
    assert_eq!(field.take_navigation(), Some(true));
    assert_eq!(field.take_navigation(), None);

    field.input_str("b", &grid);
    assert!(field.history_pending());
    field.postpone_navigation(false);
    field.input_str("c", &grid);
    assert!(!field.navigation_waiting());
}
