//! Maximum geometry under the grid heap suite's thread-local counting allocator.

use super::{budget, plain, Cell, CountCell, Grid, HyperlinkId, LOCAL_BYTES};
use sonicterm_grid::grid::{Color, UnderlineStyle, MAX_CELL_EXTRAS_BYTES};

/// No other test thread's allocations can mask a missing header, rare box or slot vector.
pub(super) fn check_view_heap(grid: &Grid, baseline: isize) {
    let owned = grid.retained_amount();
    assert_eq!(owned, grid.retained_amount_by_region().total());
    let extra = grid.view_retention().retained_amount();
    assert_eq!(extra.items, 0);
    assert_eq!(LOCAL_BYTES.with(CountCell::get) - baseline, (owned.bytes + extra.bytes) as isize);
}

/// Every cell in one generation owns both rare allocations. The next generation uses
/// plain cells so releasing the wrong backing cannot produce the expected byte delta.
pub(super) fn maximum_generations() {
    let mut rich = plain('a');
    rich.set_hyperlink(Some(HyperlinkId(7)));
    rich.set_underline_style(UnderlineStyle::Curly);
    rich.set_underline_color(Some(Color::Rgb(3, 4, 5)));
    rich.set_extras(Some("\u{0301}".repeat(MAX_CELL_EXTRAS_BYTES / 2).into_boxed_str()));
    let held = || LOCAL_BYTES.with(CountCell::get);
    for reverse in [false, true] {
        let baseline = held();
        let mut grid = Grid::new(4096, 128);
        let receipt = grid.view_retention();
        let empty = receipt.retained_amount();
        // The prototype cell predates the baseline. Only independent row payloads count.
        let plain_bytes = held();
        for row in 0..grid.rows {
            grid.row_mut(row).as_flat_slice_mut().fill(rich.clone());
        }
        let rare = usize::try_from(held() - plain_bytes).unwrap();
        assert!(rare >= 4096 * 128 * MAX_CELL_EXTRAS_BYTES);
        let plain_generation = grid.view_allocation_bytes(None) + 4096 * 128 * size_of::<Cell>();
        let first = grid.freeze_view(None);
        check_view_heap(&grid, baseline);
        for row in 0..grid.rows {
            grid.row_mut(row).as_flat_slice_mut().fill(plain('b'));
        }
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + plain_generation + rare);
        check_view_heap(&grid, baseline);
        let second = grid.freeze_view(None);
        // Moving a pinned row to history is not a displacement. The saved primary's
        // history must be exhausted when admitting the full alternate screen.
        grid.scroll_up(128);
        assert_eq!(grid.scrollback_len(), 128);
        assert!(std::ptr::eq(grid.scrollback_row(0).unwrap(), second.row_at_abs(0).unwrap()));
        check_view_heap(&grid, baseline);
        for row in 0..grid.rows {
            grid.row_mut(row).as_flat_slice_mut().fill(plain('c'));
        }
        grid.enter_alt_screen();
        assert_eq!(grid.primary_screen().scrollback_len(), 0);
        assert_eq!(grid.scrollback_evicted(), 128);
        let both = empty.bytes + 2 * plain_generation + rare;
        assert_eq!(receipt.retained_amount().bytes, both);
        check_view_heap(&grid, baseline);
        for width in [80, 4096] {
            grid.resize(width, 128);
            assert_eq!(grid.primary_screen().scrollback_len(), 0);
            assert_eq!(receipt.retained_amount().bytes, both);
            assert!(held() - baseline > budget() as isize);
            check_view_heap(&grid, baseline);
        }
        grid.leave_alt_screen();
        assert!(grid.rows_iter().all(|row| row[79].ch == 'c' && row[80] == Cell::default()));
        check_view_heap(&grid, baseline);
        for abs in 0..128 {
            assert!(first.row_at_abs(abs).unwrap().iter().all(|cell| *cell == rich));
            assert!(second.row_at_abs(abs).unwrap().iter().all(|cell| cell.ch == 'b'));
        }
        let (early, late) = if reverse { (second, first) } else { (first, second) };
        drop(early);
        let remaining = plain_generation + if reverse { rare } else { 0 };
        assert_eq!(receipt.retained_amount().bytes, empty.bytes + remaining);
        check_view_heap(&grid, baseline);
        drop(late);
        assert_eq!(receipt.retained_amount(), empty);
        check_view_heap(&grid, baseline);
        assert!(held() - baseline < budget() as isize);
        drop((grid, receipt));
        assert_eq!(held(), baseline);
    }
}
