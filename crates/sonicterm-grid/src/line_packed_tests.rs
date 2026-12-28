use super::*;
use crate::grid::{Color, Grid};
use crate::hyperlink::HyperlinkId;

fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

// Two repetitions make the palette profitable even at its limit. Every glyph is identical,
// so only exact style comparison can distinguish the representatives in this collision chain.
fn palette(count: usize) -> Vec<Cell> {
    (0..count * 2)
        .map(|index| {
            Cell::plain(
                'x',
                // Not a palette color: rows of those have a form of their own.
                Color::Rgb((index % count) as u8, 0, 0),
                Color::Default,
                CellFlags::empty(),
            )
        })
        .collect()
}

/// Entry 255 still fits. The next distinct style must reject the whole encoding without
/// moving an earlier payload, even though the repeated second half would save bytes.
#[test]
fn cold_history_pack_rejects_the_next_style_after_255_without_mutating_input() {
    let mut accepted = palette(255);
    let packed = PackedRow::pack(&mut accepted, 510).unwrap();
    assert_eq!(packed.cells.len(), 255);
    assert_eq!(packed.cell(509).fg, Color::Rgb(254, 0, 0));
    let mut input = palette(256);
    input[0].set_extras(Some("\u{301}".into()));
    input[256] = input[0].clone();
    let before = input.clone();
    let extras = input[0].extras().unwrap().as_ptr();
    assert!(PackedRow::pack(&mut input, 512).is_none());
    assert_eq!(input, before);
    assert_eq!(input[0].extras().unwrap().as_ptr(), extras);
    let mut line = Line::from_flat(input);
    assert!(!line.pack_cold());
    assert_eq!(line.as_flat_slice(), before);
}

/// A different pad makes the original implicit tail explicit exactly once. Reusing an
/// existing code and adding a new style both preserve the original columns.
#[test]
fn cold_history_grow_changes_padding_without_recoloring_the_implicit_tail() {
    let mut source = palette(3);
    source.resize(96, plain('.'));
    let mut line = Line::from_flat(source.clone());
    assert!(line.pack_cold());
    for (width, fill) in [(103, source[0].clone()), (118, plain('!')), (127, plain('!'))] {
        source.resize(width, fill.clone());
        line.resize(width, fill);
        assert_eq!(line.to_vec(), source);
        let LineStorage::Packed { row, .. } = line.storage() else { panic!("must remain packed") };
        assert_eq!(row.codes.len(), if width == 103 { 97 } else { 104 });
        assert_eq!(row.cells.len(), if width == 103 { 4 } else { 5 });
    }
}

// The two wide cells take the last two initial codes. The first pad fills code 256;
// a second distinct pad cannot be represented by a byte even when a cut removes the pair.
fn saturated() -> (Line, Vec<Cell>) {
    let mut source = palette(253);
    source.push(Cell::plain('中', Color::Default, Color::Default, CellFlags::WIDE));
    source.push(Cell::plain(' ', Color::Default, Color::Default, CellFlags::WIDE_CONT));
    let mut line = Line::from_flat(source.clone());
    assert!(line.pack_cold());
    source.resize(512, plain('.'));
    line.resize(512, plain('.'));
    let LineStorage::Packed { row, .. } = line.storage() else { panic!("the last code fits") };
    assert_eq!(row.cells.len(), 256);
    assert_eq!(line.to_vec(), source);
    (line, source)
}

/// Exhaustion falls back without a wrapped index, for both public width-changing APIs.
#[test]
fn cold_history_full_palette_grow_flattens_and_preserves_every_cell() {
    let (mut line, mut expected) = saturated();
    let mut storage = line.storage().clone();
    expected.resize(516, plain('!'));
    line.resize(516, plain('!'));
    storage.resize(516, plain('!'));
    assert_eq!(line.as_flat_slice(), expected);
    assert_eq!(&storage, line.storage());
}

/// Unlike Line::resize, raw truncation must retain a trailing wide lead. The custom
/// repair cell at saturation requires the same flat fallback as an unrepresentable pad.
#[test]
fn cold_history_truncate_and_saturated_wide_repair_keep_distinct_contracts() {
    let (mut line, mut expected) = saturated();
    let mut raw = line.clone();
    let edge = expected.iter().position(|cell| cell.flags.contains(CellFlags::WIDE)).unwrap();
    expected.truncate(edge + 1);
    raw.truncate(edge + 1);
    assert!(matches!(raw.storage(), LineStorage::Packed { .. }));
    assert_eq!(raw.to_vec(), expected);
    assert!(raw[edge].flags.contains(CellFlags::WIDE));
    line.resize(edge + 1, plain('!'));
    expected[edge] = plain('!');
    assert_eq!(line.as_flat_slice(), expected);
    raw.truncate(0);
    assert!(raw.is_empty() && raw.storage().is_flat());
}

/// A mutable borrow must isolate duplicate codes, transfer rich metadata, and leave
/// the original packed donor readable through both owned and borrowed range iterators.
#[test]
fn cold_history_in_place_mutation_flattens_only_the_edited_line() {
    let mut original = palette(4);
    original[1].set_hyperlink(Some(HyperlinkId(13)));
    original[5] = original[1].clone();
    let mut donor = Line::from_flat(original.clone());
    assert!(donor.pack_cold());
    let mut owned = donor.storage().clone();
    assert_eq!(owned.get(1), Some(original[1].clone()));
    assert_eq!(owned.get_range(1, 7).collect::<Vec<_>>(), original[1..7]);
    assert!(owned.set(1, plain('!')));
    let mut edited = donor.clone();
    edited[1] = plain('!');
    assert!(edited.storage().is_flat());
    assert_eq!(&owned, edited.storage());
    assert_eq!(edited[5].hyperlink(), Some(HyperlinkId(13)));
    assert_eq!(donor.storage().iter().collect::<Vec<_>>(), original);
    assert_eq!(donor.to_vec(), original);
    assert!(matches!(donor.storage(), LineStorage::Packed { .. }));
}

/// A nonuniform full-width eject releases no blank buffer, so the oldest packed slot
/// must go through clear_for_reuse, with just one allocation and no stale rich payload.
#[test]
fn cold_history_capacity_recycles_the_oldest_packed_slot_as_a_clean_blank() {
    let mut grid = Grid::new(80, 1);
    grid.set_scrollback_limit(257);
    for _ in 0..257 {
        let mut cells = palette(40);
        cells[0].set_hyperlink(Some(HyperlinkId(91)));
        *grid.row_mut(0) = Line::from_flat(cells);
        grid.scroll_up(1);
    }
    grid.compact_cold_history();
    let oldest = grid.scrollback_row(0).unwrap();
    assert!(matches!(oldest.storage(), LineStorage::Packed { .. }));
    assert_eq!(oldest[0].hyperlink(), Some(HyperlinkId(91)));
    let incoming = Line::from_flat(palette(40));
    *grid.row_mut(0) = incoming.clone();
    let allocations = grid.row_storage_allocs();
    let fill = plain('#');
    grid.scroll_up_with(1, fill.clone());
    assert_eq!(grid.row_storage_allocs() - allocations, 1);
    assert_eq!((grid.scrollback_evicted(), grid.scrollback_len()), (1, 257));
    assert_eq!(grid.scrollback_row(256), Some(&incoming));
    assert!(grid.scrollback_row(256).unwrap().storage().is_flat());
    assert_eq!(grid.row(0).as_flat_slice(), vec![fill; 80]);
    assert_eq!(grid.row(0).fat_attribute_bytes(), 0);
    assert!(!grid.row(0).soft_wrapped_from_previous());
}

/// Keep the FIFO length, row width, hot suffix and allocation shape fixed. Only the number
/// of distinct plain digits changes as the oldest packed build lines are replaced. A row a view
/// reads as it leaves the screen stays flat, so only the cold pass packs it, once it is old enough.
#[test]
fn cold_history_fixed_width_counters_plateau_at_full_scrollback() {
    for pinned in [false, true] {
        check_counter_plateau(pinned);
    }
}

fn check_counter_plateau(pinned: bool) {
    const LIMIT: usize = 320;
    let mut grid = Grid::new(120, 1);
    grid.set_scrollback_limit(LIMIT);
    let mut plateau = None;
    for round in [0, 1234, 1234, 0] {
        for line in 0..LIMIT {
            let text = format!(
                "[{round:05}:{:02}] building target/debug/deps/module.rs ... ok",
                line % 40
            );
            let row = grid.row_mut(0);
            for (column, character) in text.chars().enumerate() {
                row[column].ch = character;
            }
            let view = pinned.then(|| grid.freeze_view(None));
            grid.scroll_up(1);
            drop(view);
            grid.compact_cold_history();
        }
        assert_eq!(grid.scrollback_len(), LIMIT);
        assert_eq!(grid.budget_trimmed_rows(), 0);
        for (index, row) in grid.scrollback_iter().enumerate() {
            let packs = !pinned || index < 64;
            assert_eq!(matches!(row.storage(), LineStorage::Packed { .. }), packs);
            let prefix = format!("[{round:05}:{:02}]", index % 40);
            assert!(row.get_range(0, prefix.len()).map(|cell| cell.ch).eq(prefix.chars()));
        }
        let held = grid.retained_amount().bytes;
        assert_eq!(held, *plateau.get_or_insert(held), "counter {round:05} pinned {pinned}");
    }
}

/// Plain codes must remain addressable after a cut, padding and mutation. Any styled,
/// marked or linked ASCII cell must still retain its full identity in an otherwise plain row.
#[test]
fn cold_history_ascii_clip_pad_and_rich_exceptions_round_trip() {
    let source: Vec<_> =
        (0u8..=127).cycle().take(384).map(|byte| plain(char::from(byte))).collect();
    let mut line = Line::from_flat(source.clone());
    assert!(line.pack_cold());
    assert_eq!(line.to_vec(), source);
    line.truncate(103);
    let mut expected = source[..103].to_vec();
    for (width, fill) in [(128, Cell::default()), (160, plain('!')), (200, plain('界'))] {
        line.resize(width, fill.clone());
        expected.resize(width, fill);
        assert_eq!(line.to_vec(), expected);
    }
    for index in 0..6 {
        let mut rich = source.clone();
        match index {
            0 => rich[5].fg = Color::Indexed(2),
            1 => rich[5].bg = Color::Rgb(1, 2, 3),
            2 => rich[5].flags.insert(CellFlags::PROMPT_INPUT),
            3 => rich[5].set_hyperlink(Some(HyperlinkId(5))),
            4 => rich[5].set_extras(Some("\u{301}".into())),
            _ => rich[5].set_underline_color(Some(Color::Indexed(2))),
        }
        let mut line = Line::from_flat(rich.clone());
        assert!(line.pack_cold());
        assert_eq!(line.to_vec(), rich);
        assert_ne!(line[5], line[133]);
    }
}
