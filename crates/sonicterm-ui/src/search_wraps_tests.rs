use super::*;

/// Every unit agrees with a walk over the listed rows, for short lines, lines longer than one
/// unit, and lines whose first rows were evicted.
#[test]
fn units_cover_each_line_once_with_bounded_parts() {
    for evicted in [0, 1, 63, 100] {
        let continues = |row: usize| !matches!(row, 0 | 1 | 4 | 5 | 9 | 210 | 211);
        let mut wraps = Wraps::new(evicted, false);
        (0..215).for_each(|row| wraps.push(row, continues(row)));
        let mut row = 0;
        while row < 215 {
            let unit = wraps.unit(row);
            assert_eq!(unit.start, row, "units are adjacent");
            assert!((1..128).contains(&unit.len()));
            assert!(unit.clone().skip(1).all(continues), "a unit stays inside one line");
            let cut = (evicted as usize + unit.end).is_multiple_of(64);
            assert!(unit.end == 215 || !continues(unit.end) || cut);
            assert!(unit.clone().all(|inside| wraps.unit(inside) == unit));
            row = unit.end;
        }
    }
}

/// Eviction inside a long line changes only the unit that lost rows: later cuts stay on the same
/// document rows, so their results can be kept.
#[test]
fn eviction_moves_only_the_first_cut_of_a_long_line() {
    let mut wraps = Wraps::new(0, false);
    (0..400).for_each(|row| wraps.push(row, row != 0));
    let later = wraps.rebased(70, 400);
    assert_eq!(later.unit(0), 0..122);
    for row in 122..330 {
        let before = wraps.unit(row + 70);
        assert_eq!(later.unit(row).start + 70, before.start);
    }
}
