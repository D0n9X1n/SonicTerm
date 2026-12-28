use super::*;

/// Write `text` one character at a time, joining clusters as mode 2027 does.
fn write(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        if !grid.join_cluster(character, None, Cell::default()) {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
    }
}

/// The lead cell's text at `row` and `column`, and whether it is wide.
fn cluster(grid: &Grid, row: u16, column: usize) -> (String, bool) {
    let cell = &grid.row(row)[column];
    let text = format!("{}{}", cell.ch, cell.extras().unwrap_or_default());
    (text, cell.flags.contains(CellFlags::WIDE))
}

/// Each cluster fills one or two columns, however many characters it has.
#[test]
fn a_cluster_takes_the_columns_a_program_counts() {
    for (text, columns) in [
        ("\u{2764}\u{fe0f}", 2),
        ("👨\u{200d}👩\u{200d}👧", 2),
        ("👍🏽", 2),
        ("🇺🇸", 2),
        ("1\u{fe0f}\u{20e3}", 2),
        ("e\u{301}", 1),
        ("क\u{94d}ष", 1),
        ("ᄀ\u{1161}\u{11a8}", 2),
        ("각\u{11a8}", 2),
        ("a\u{fe0f}", 1),
    ] {
        let mut grid = Grid::new(12, 2);
        write(&mut grid, text);
        assert_eq!(grid.cursor.col, columns, "{text}");
        assert_eq!(cluster(&grid, 0, 0), (text.to_owned(), columns == 2), "{text}");
        write(&mut grid, "x");
        assert_eq!(grid.row(0)[usize::from(columns)].ch, 'x', "{text}");
    }
}

/// Neighbors that only look alike stay apart: a third flag letter, plain letters, two ideographs.
#[test]
fn separate_clusters_keep_their_own_cells() {
    let mut grid = Grid::new(12, 2);
    write(&mut grid, "🇺🇸🇫🇷中文ab");
    assert_eq!(cluster(&grid, 0, 0), ("🇺🇸".to_owned(), true));
    assert_eq!(cluster(&grid, 0, 2), ("🇫🇷".to_owned(), true));
    assert_eq!(cluster(&grid, 0, 4), ("中".to_owned(), true));
    assert_eq!(cluster(&grid, 0, 8), ("a".to_owned(), false));
    assert_eq!(grid.cursor.col, 10);
}

/// A cluster that becomes wide in the last column moves to the next row, as a wide character would.
/// Without autowrap it stays narrow, because nothing may leave the row.
#[test]
fn a_cluster_that_widens_at_the_margin_wraps() {
    let mut grid = Grid::new(4, 2);
    write(&mut grid, "abc\u{2764}\u{fe0f}x");
    assert_eq!(grid.row(0)[3].ch, ' ');
    assert_eq!(cluster(&grid, 1, 0), ("\u{2764}\u{fe0f}".to_owned(), true));
    assert_eq!((grid.cursor.row, grid.cursor.col), (1, 3));
    let mut pinned = Grid::new(4, 2);
    pinned.set_autowrap(false);
    write(&mut pinned, "abc\u{2764}\u{fe0f}");
    assert_eq!(cluster(&pinned, 0, 3), ("\u{2764}\u{fe0f}".to_owned(), false));
}

/// Widening over half of a wide character blanks its other half.
#[test]
fn a_cluster_that_widens_repairs_the_pair_it_covers() {
    let mut grid = Grid::new(6, 1);
    write(&mut grid, "a中b");
    grid.goto(0, 0);
    write(&mut grid, "\u{2764}\u{fe0f}");
    assert_eq!(cluster(&grid, 0, 0), ("\u{2764}\u{fe0f}".to_owned(), true));
    assert_eq!(grid.row(0)[2].ch, ' ');
    assert!(!grid.row(0)[2].flags.contains(CellFlags::WIDE_CONT));
    assert_eq!(grid.row(0)[3].ch, 'b');
}

/// The bulk writer may take a character only when no cluster before it can go on with it.
#[test]
fn text_written_in_bulk_never_joins() {
    for character in ('\u{20}'..='\u{ffff}').filter(|character| !Grid::may_join_cluster(*character))
    {
        for before in ["a", "\u{2764}\u{fe0f}\u{200d}", "ᄀ", "🇺", "中"] {
            let text = format!("{before}{character}");
            assert_eq!(text.graphemes(true).count(), 2, "{text:?}");
        }
    }
}

/// A cluster that widens at the margin leaves its row, and that row's content stamp says so: a selection or
/// a frame bound to the row must not take it for unchanged.
#[test]
fn the_row_a_cluster_leaves_is_stamped() {
    let mut grid = Grid::new(4, 3);
    write(&mut grid, "abc\u{2764}");
    let view = grid.freeze_view(None);
    let before = grid.row_content_seq_at_abs(0).expect("the first row");
    write(&mut grid, "\u{fe0f}");
    assert_eq!(grid.row(0)[3].ch, ' ');
    assert!(grid.row_content_seq_at_abs(0).expect("the first row") > before);
    assert_eq!(view.row_at_abs(0).expect("the frozen row")[3].ch, '\u{2764}');
}

/// In insert mode a cluster makes room once: for one column when it is narrow, and for one more when it
/// widens. At the margin it makes room on the row it wraps to.
#[test]
fn a_widening_cluster_is_inserted_once() {
    let text = |grid: &Grid, row| grid.row(row).iter().map(|cell| cell.ch).collect::<String>();
    let mut grid = Grid::new(8, 2);
    write(&mut grid, "ABCDEF");
    grid.goto(0, 0);
    grid.set_insert_mode(true);
    write(&mut grid, "\u{2764}\u{fe0f}");
    assert_eq!(text(&grid, 0), "\u{2764} ABCDEF");
    assert!(grid.insert_mode() && cluster(&grid, 0, 0).1);
    let mut wrapped = Grid::new(4, 2);
    write(&mut wrapped, "abc");
    wrapped.goto(1, 0);
    write(&mut wrapped, "wxyz");
    wrapped.goto(0, 3);
    wrapped.set_insert_mode(true);
    write(&mut wrapped, "\u{2764}\u{fe0f}");
    assert_eq!((text(&wrapped, 0), text(&wrapped, 1)), ("abc ".into(), "\u{2764} wx".into()));
}
