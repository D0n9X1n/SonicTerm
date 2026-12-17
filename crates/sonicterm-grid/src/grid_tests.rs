use super::*;

/// A replacement can share every local stamp with the source. Never recycle a key after
/// exhaustion, and decline reuse once a content edit might leave the sequence unchanged.
#[test]
fn selection_keys_distinguish_grids_and_refuse_saturated_clocks() {
    let mut grid = Grid::new(10, 3);
    let first = grid.selection_content_key().unwrap();
    assert_ne!(first, Grid::new(10, 3).selection_content_key().unwrap());
    grid.row_mut(0)[0].ch = 'x';
    assert_ne!(Some(first), grid.selection_content_key());
    grid.enter_alt_screen();
    assert_ne!(grid.selection_content_key(), grid.primary_screen().selection_content_key());
    grid.leave_alt_screen();
    grid.content_seq = MAX_LINE_CONTENT_SEQ;
    assert_eq!(grid.selection_content_key(), None);
    let next = std::sync::atomic::AtomicU64::new(u64::MAX - 1);
    assert_eq!(issue_grid_identity(&next), u64::MAX - 1);
    assert_eq!(issue_grid_identity(&next), 0);
    assert_eq!(issue_grid_identity(&next), 0);
}

#[test]
fn bounded_grid_size_caps_axes_and_total_cells() {
    let (cols, rows) = bounded_grid_size(u64::MAX, u64::MAX);

    assert!(cols <= MAX_GRID_AXIS);
    assert!(rows <= MAX_GRID_AXIS);
    assert!(u32::from(cols) * u32::from(rows) <= MAX_GRID_CELLS);
}
