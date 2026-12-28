//! The remembered blank end of a row: what it saves, and that no edit leaves it wrong.
use super::*;
use crate::grid::{CellFlags, Color, Grid, RowSlot, UnderlineStyle};
use crate::line::{Line, FILL_COMPARISONS};
use sonicterm_types::HyperlinkId;

fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// Cells compared while a row of `text_columns` characters in `color` scrolls into history.
fn eject_comparisons(cols: u16, text_columns: usize, color: Color) -> usize {
    let mut grid = Grid::new(cols, 2);
    let mut comparisons = 0;
    // The first scrolls eject the initial rows; the last one ejects a row that was recycled.
    for _ in 0..4 {
        grid.carriage_return();
        for index in 0..text_columns {
            let character = char::from(b'a' + (index % 26) as u8);
            grid.put_char(character, color, Color::Default, CellFlags::empty());
        }
        grid.goto(1, 0);
        FILL_COMPARISONS.set(0);
        grid.scroll_up(1);
        comparisons = FILL_COMPARISONS.get();
        grid.goto(0, 0);
    }
    let ejected = grid.scrollback_iter().last().unwrap();
    assert_eq!(ejected.iter().filter(|cell| cell.ch != ' ').count(), text_columns);
    assert_eq!(ejected.packed(), !matches!(color, Color::Rgb(..)));
    comparisons
}

/// A row leaving the screen is read as far as its text, however wide the window is, whether it is stored
/// as codes or trimmed.
#[test]
fn an_eject_reads_text_columns_not_the_window_width() {
    let colors = [Color::Default, Color::Indexed(2), Color::Rgb(1, 2, 3)];
    for (text_columns, color) in
        [1, 5, 40].into_iter().flat_map(|text| colors.map(|color| (text, color)))
    {
        let narrow = eject_comparisons(125, text_columns, color);
        let wide = eject_comparisons(4096, text_columns, color);
        assert_eq!(narrow, wide, "{text_columns} text columns in {color:?}");
        assert!(narrow >= text_columns.min(2), "the scan is counted");
        // The tail is remembered to a step, and pricing a run encoding reads a few more cells.
        assert!(
            narrow <= text_columns + TAIL_STEP_COLUMNS + 8,
            "{narrow} comparisons for {text_columns} text columns"
        );
    }
}

/// Cells compared while a display snapshot packs a screen of rows holding `text`, first as new rows
/// and then rewritten and erased to their end while the first snapshot still holds them.
fn snapshot_comparisons(cols: u16, text: &[u8]) -> [usize; 2] {
    let mut grid = Grid::new(cols, 4);
    let mut held = Vec::new();
    [false, true].map(|erases| {
        for row in 0..4 {
            grid.goto(row, 0);
            for &byte in text {
                grid.put_char(char::from(byte), Color::Default, Color::Default, CellFlags::empty());
            }
            if erases {
                grid.erase_line_to_end();
            }
        }
        FILL_COMPARISONS.set(0);
        held.push(grid.freeze_display_view(None));
        let comparisons = FILL_COMPARISONS.get();
        for row in 0..4 {
            let packed = matches!(grid.row(row).storage(), LineStorage::Packed { .. });
            assert!(packed, "row {row} erases {erases}");
            assert_eq!(grid.row(row)[0].ch, char::from(text[0]));
        }
        comparisons
    })
}

/// A snapshot reads a short row as far as its text, however wide the window is, for new rows and
/// for rows rewritten after an earlier snapshot.
#[test]
fn a_snapshot_reads_text_columns_not_the_window_width() {
    for text in [&b"y"[..], b"twenty columns text."] {
        let narrow = snapshot_comparisons(125, text);
        assert_eq!(narrow, snapshot_comparisons(4096, text));
        // Each row: its last column, back over the step to the text, then the text itself.
        let most = 4 * (1 + TAIL_STEP_COLUMNS + text.len() + 2);
        assert!(narrow.iter().all(|comparisons| *comparisons <= most), "{narrow:?} over {most}");
    }
}

/// The tail fits in bits the stamp word already had, so no stored row grows.
#[test]
fn the_tail_adds_no_bytes_to_a_row() {
    assert_eq!(size_of::<Line>(), size_of::<LineStorage>() + size_of::<u64>());
    assert_eq!(size_of::<RowSlot>(), size_of::<Line>());
}

/// The stamp, the wrap mark and the tail share one word without disturbing each other, even when
/// the stamp saturates or the tail is past the last column the code can name.
#[test]
fn stamp_wrap_and_tail_are_independent() {
    let mut row = StampedStorage::uniform(vec![Cell::default(); 5000]);
    row.set_soft_wrapped(true);
    row.set_content_seq(u64::MAX);
    assert_eq!((row.content_seq(), row.soft_wrapped()), (MAX_LINE_CONTENT_SEQ, true));
    assert_eq!(row.tail_start(), 0);
    row.cells_mut(3, 4)[0] = plain('x');
    assert_eq!(row.tail_start(), TAIL_STEP_COLUMNS);
    row.set_soft_wrapped(false);
    row.set_content_seq(7);
    assert_eq!((row.content_seq(), row.soft_wrapped(), row.tail_start()), (7, false, 16));
    row.cells_mut(4064, 4065)[0] = plain('x');
    assert_eq!(row.tail_start(), 5000, "a column no code can name leaves the tail unknown");
    assert_eq!(row.content_seq(), 7);
}

/// Every way to borrow more than named columns forgets the tail.
#[test]
fn whole_row_borrows_forget_the_tail() {
    let edits: [fn(&mut Line); 5] = [
        |line| line.as_vec_mut()[90] = plain('x'),
        |line| line.as_flat_slice_mut()[90] = plain('x'),
        |line| *line.iter_mut().nth(90).unwrap() = plain('x'),
        |line| *line.row.storage_mut() = LineStorage::Flat(vec![plain('x'); 100]),
        |line| line.resize(120, plain('x')),
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let mut line = Line::flat_filled(100, Cell::default());
        assert_eq!(line.row.tail_start(), 0);
        edit(&mut line);
        assert_eq!(line.row.tail_start(), line.len(), "edit {index}");
    }
}

/// The grid's own edits in any order leave each row compacting exactly as a row of the same cells
/// with nothing remembered: the same form, contents and released buffer. Packing for a snapshot
/// decides the same way too, and keeps the row's stamp and wrap mark.
#[test]
fn compaction_after_any_edits_equals_the_full_scan() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut pick = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound as u64) as usize
    };
    let mut linked = plain(' ');
    linked.set_hyperlink(Some(HyperlinkId(9)));
    let fills = [
        Cell::default(),
        Cell::plain(' ', Color::Default, Color::Indexed(4), CellFlags::empty()),
        linked,
        plain('x'),
    ];
    for round in 0..60 {
        let mut grid = Grid::new([40, 125, 300][pick(3)], 5);
        grid.set_scrollback_limit([0, 4, 100][pick(3)]);
        let mut views = Vec::new();
        for step in 0..60 {
            let (row, col) = (pick(5) as u16, pick(usize::from(grid.cols)) as u16);
            let count = pick(usize::from(grid.cols)) + 1;
            let fill = fills[pick(fills.len())].clone();
            grid.goto(row, col);
            match pick(18) {
                0..=3 => {
                    let text = vec![b'a' + pick(26) as u8; pick(30) + 1];
                    let _ = grid.try_put_ascii_run(&text, fill.fg, fill.bg, fill.flags);
                }
                4 => grid.put_char('界', fill.fg, fill.bg, fill.flags),
                5 => grid.put_char('\u{301}', fill.fg, fill.bg, fill.flags),
                6 => grid.put_char_styled(
                    'q',
                    fill.fg,
                    fill.bg,
                    fill.flags,
                    fill.hyperlink(),
                    UnderlineStyle::Curly,
                    None,
                ),
                7 => grid.erase_line_to_end_with(fill),
                8 => grid.erase_line_to_start_with(fill),
                9 => grid.erase_cells_with(row, col, count, fill),
                10 => grid.insert_cells_with(row, col, count, fill),
                11 => grid.delete_cells_with(row, col, count, fill),
                12 => grid.scroll_up_with(1 + pick(3) as u16, fill),
                13 => grid.scroll_region_down_with(1, 3, 1, fill),
                14 => grid.erase_below_with(fill),
                15 => grid.resize([40, 125, 300][pick(3)], 5),
                16 => {
                    // A view pins rows, so later edits copy them; dropping one unpins them.
                    views.push(grid.freeze_display_view(None));
                    if views.len() > 2 {
                        views.remove(0);
                    }
                }
                _ => grid.row_mut(row)[usize::from(col)] = fill,
            }
            for row in 0..grid.rows {
                let mut kept = grid.row(row).clone();
                if !kept.storage().is_flat() {
                    continue;
                }
                let mut scanned = Line::from_flat(kept.to_vec());
                let context = format!("round {round} step {step} row {row}");
                let mut shown = (kept.clone(), scanned.clone());
                shown.0.pack_display_text();
                shown.1.pack_display_text();
                assert_eq!(shown.0.storage(), shown.1.storage(), "{context}: snapshot form");
                let marks = |line: &Line| (line.content_seq(), line.soft_wrapped_from_previous());
                assert_eq!(marks(&shown.0), marks(&kept), "{context}: stamp and wrap mark");
                let compact = |line: &mut Line| {
                    line.compact_for_history(&mut None, &mut RowBuffers::default())
                        .map(|ejected| ejected.cells)
                };
                let released = (compact(&mut kept), compact(&mut scanned));
                assert_eq!(released.0, released.1, "{context}: released cells");
                assert_eq!(kept.storage(), scanned.storage(), "{context}: stored form");
            }
        }
    }
}
