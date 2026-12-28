//! Packing a row as it leaves the screen: what fits, which buffers it reuses, and later resizes.
use super::*;
use crate::hyperlink::HyperlinkId;

/// The most cells outside plain ASCII that an ejected row may hold and still pack.
const PALETTE: usize = 64;

fn plain(character: char) -> Cell {
    Cell::plain(character, Color::Default, Color::Default, CellFlags::empty())
}

/// A cell of its own link, with marks in a string outside its box when `marked`.
fn rich(index: usize, marked: bool) -> Cell {
    let mut cell = plain('r');
    cell.set_hyperlink(Some(HyperlinkId(index as u64 + 1)));
    if marked {
        cell.set_extras(Some("\u{301}".repeat(12).into_boxed_str()));
    }
    cell
}

/// `width` columns: one plain letter, then `cells`, then blanks.
fn padded(cells: impl IntoIterator<Item = Cell>, width: usize) -> Vec<Cell> {
    let mut row: Vec<Cell> = std::iter::once(plain('a')).chain(cells).collect();
    assert!(row.len() < width);
    row.resize(width, Cell::default());
    row
}

/// Enough plain letters that the bytes they save pay for a packed row's header and codes.
fn words() -> impl Iterator<Item = Cell> {
    "some plain text".chars().map(plain)
}

/// `count` wide characters in `color`, each with its second half.
fn wide_pairs(count: usize, color: Color) -> impl Iterator<Item = Cell> {
    (0..count).flat_map(move |index| {
        let lead = char::from_u32(0x4e00 + index as u32).unwrap();
        [
            Cell::plain(lead, color, Color::Default, CellFlags::WIDE),
            Cell::plain(' ', color, Color::Default, CellFlags::WIDE_CONT),
        ]
    })
}

/// The packed row inside `line`.
fn packed(line: &Line) -> &PackedRow {
    let LineStorage::Packed { row, .. } = line.storage() else { panic!("the row must pack") };
    row
}

fn mark_addresses(line: &Line) -> Vec<*const u8> {
    line.iter().filter_map(Cell::extras).map(str::as_ptr).collect()
}

/// A palette that is exactly full packs and moves each payload once. One cell more declines without
/// moving anything, so the row is then trimmed with every payload where it was.
#[test]
fn an_eject_packs_up_to_a_full_palette_and_moves_nothing_past_it() {
    for (count, packs) in [(PALETTE - 1, true), (PALETTE, true), (PALETTE + 1, false)] {
        let source = padded(words().chain((0..count).map(|index| rich(index, true))), 200);
        let mut line = Line::from_flat(source.clone());
        let marks = mark_addresses(&line);
        assert_eq!(marks.len(), count);
        let mut spare = None;
        let packed_here = line.pack_for_history(&mut spare);
        assert_eq!(packed_here.is_some(), packs, "{count} rich cells");
        assert_eq!(line.packed(), packs);
        assert_eq!(line.to_vec(), source);
        assert_eq!(mark_addresses(&line), marks, "payloads move, they are not cloned");
        if let Some(ejected) = packed_here {
            assert!(ejected.allocated);
            assert_eq!(ejected.cells, vec![Cell::default(); 200]);
            assert_eq!(packed(&line).cells.len(), count);
        } else {
            let released = line
                .compact_for_history(&mut spare, &mut RowBuffers::default())
                .expect("the blanks still trim");
            assert!(line.is_trimmed());
            assert_eq!(released.cells.len(), 199);
            assert_eq!(line.to_vec(), source);
            assert_eq!(mark_addresses(&line), marks);
        }
    }
}

/// Every plain second half of a wide pair shares one code, so a palette holds one lead less than it
/// has room for. A second half in another style or with its own link never aliases that code.
#[test]
fn wide_pairs_share_one_second_half_but_never_across_styles_or_links() {
    for (count, packs) in [(PALETTE - 1, true), (PALETTE, false)] {
        let source = padded(wide_pairs(count, Color::Default), 200);
        let mut line = Line::from_flat(source.clone());
        assert_eq!(line.pack_for_history(&mut None).is_some(), packs, "{count} pairs");
        assert_eq!(line.to_vec(), source);
    }
    let mut cells: Vec<Cell> = wide_pairs(3, Color::Default).collect();
    cells.extend(wide_pairs(3, Color::Indexed(2)));
    cells.extend(wide_pairs(2, Color::Default));
    cells[3].set_hyperlink(Some(HyperlinkId(8)));
    let source = padded(cells, 80);
    let mut line = Line::from_flat(source.clone());
    assert!(line.pack_for_history(&mut None).is_some());
    assert_eq!(line.to_vec(), source);
    // Eight leads; the default second half before the color and again after it, the linked one, and
    // the colored one.
    assert_eq!(packed(&line).cells.len(), 8 + 4);
    assert_eq!(line[4].hyperlink(), Some(HyperlinkId(8)));
    assert_eq!(line[2].hyperlink(), None);
}

/// A row stays as it was when its blank end or its first cell is styled, when its fill owns rare
/// attributes, or when its few plain cells cannot pay for the header and codes.
#[test]
fn an_eject_leaves_rows_that_packing_would_not_shrink() {
    let rich_fill = {
        let mut row = padded([], 80);
        row[1..].fill(rich(0, true));
        row
    };
    let mut colored_fill = padded([], 80);
    colored_fill[1..].fill(Cell::plain(' ', Color::Default, Color::Indexed(4), CellFlags::empty()));
    let mut colored_start = padded([], 80);
    colored_start[0].fg = Color::Indexed(2);
    let mostly_rich = padded((0..38).map(|index| rich(index, false)), 40);
    let short = padded([rich(0, false)], 80);
    for (index, source) in
        [rich_fill, colored_fill, colored_start, mostly_rich, short].into_iter().enumerate()
    {
        let mut line = Line::from_flat(source.clone());
        let buffer = line.as_flat_slice().as_ptr();
        assert!(line.pack_for_history(&mut None).is_none(), "row {index}");
        assert_eq!(line.as_flat_slice(), source, "row {index}");
        assert_eq!(line.as_flat_slice().as_ptr(), buffer);
    }
}

/// An evicted packed row lends its buffers only when they fit. Whatever it held, a small code buffer
/// is replaced, a much larger one and a palette nothing needs are released, and none of its cells
/// survive in the arriving row.
#[test]
fn an_eject_reuses_only_buffers_that_fit_and_keeps_nothing_in_them() {
    let text = |letters: usize, styled: usize| {
        let mut row =
            padded((0..letters).map(|index| plain(char::from(b'a' + index as u8 % 26))), 400);
        for (index, cell) in row[1..].iter_mut().take(styled).enumerate() {
            *cell = rich(index, true);
        }
        row
    };
    let evict = |source: Vec<Cell>, dictionary: bool| {
        let mut line = Line::from_flat(source);
        if dictionary {
            // The cold pass gives every distinct cell a palette entry, plain ones included.
            assert!(line.pack_cold());
            assert_eq!(packed(&line).palette_start, 0);
        } else {
            assert!(line.pack_for_history(&mut None).is_some());
        }
        let storage = line.take_emptied(&mut RowBuffers::default());
        assert!(line.is_empty() && line.storage().is_flat());
        storage
    };
    // Letters and styled cells of the evicted row, whether the cold pass packed it, letters and
    // styled cells of the arriving one, and whether that one needs a new buffer.
    for (evicted, dictionary, arriving, allocates) in [
        ((60, 0), false, (60, 0), false),
        ((60, 0), false, (40, 0), false),
        ((60, 0), false, (90, 0), true),
        ((300, 0), false, (10, 0), true),
        ((60, 30), false, (60, 30), false),
        ((60, 30), false, (60, 4), true),
        ((60, 30), false, (60, 0), false),
        ((60, 30), true, (60, 0), false),
        ((60, 0), false, (60, 5), true),
    ] {
        let context = format!("{evicted:?} then {arriving:?}");
        let mut spare = Some(evict(text(evicted.0, evicted.1), dictionary));
        let source = text(arriving.0, arriving.1);
        let mut line = Line::from_flat(source.clone());
        line.set_content_seq(77);
        line.set_soft_wrapped_from_previous(true);
        let ejected =
            line.compact_for_history(&mut spare, &mut RowBuffers::default()).expect("text packs");
        assert_eq!(ejected.allocated, allocates, "{context}");
        assert_eq!(ejected.cells, vec![Cell::default(); 400]);
        assert!(spare.is_none(), "{context}: the evicted row's buffers were taken or released");
        assert_eq!(line.to_vec(), source, "{context}");
        assert_eq!((line.content_seq(), line.soft_wrapped_from_previous()), (77, true));
        let row = packed(&line);
        assert_eq!(row.palette_start, FIRST_PALETTE_CODE);
        assert_eq!((row.codes.len(), row.cells.len()), (arriving.0 + 2, arriving.1), "{context}");
        assert!(row.codes.capacity() <= row.codes.len() * 2 + 64, "{context}");
        assert!(row.cells.capacity() <= arriving.1 * 2 + 8, "{context}");
        let payload = arriving.1 * rich(0, true).rare_heap_bytes();
        assert_eq!(line.fat_attribute_bytes(), payload, "{context}");
        let header = size_of::<PackedRow>();
        let buffers = row.codes.capacity() + row.cells.capacity() * size_of::<Cell>();
        assert_eq!(line.approx_capacity_byte_size(), header + buffers, "{context}");
    }
}

/// A packed eject has no use for a flat or trimmed row's cells, so they stay for the blank row. A
/// declined one takes nothing either.
#[test]
fn an_eject_leaves_other_evicted_forms_to_the_caller() {
    let spares: [fn(&mut Line); 3] = [
        |_| {},
        |line| assert!(line.try_trim().is_some()),
        |line| {
            line.fill_all(rich(0, true));
            assert!(line.try_compress());
        },
    ];
    for (index, shape) in spares.into_iter().enumerate() {
        for colored in [false, true] {
            let mut evicted = Line::from_flat(padded((0..4).map(|index| rich(index, true)), 80));
            shape(&mut evicted);
            let mut spare = Some(evicted.take_emptied(&mut RowBuffers::default()));
            let mut source = padded([plain('b')], 80);
            if colored {
                source[0].fg = Color::Rgb(1, 2, 3);
                source[79].fg = Color::Rgb(1, 2, 3);
            }
            let mut line = Line::from_flat(source.clone());
            assert_eq!(
                line.compact_for_history(&mut spare, &mut RowBuffers::default()).is_none(),
                colored
            );
            assert_eq!(line.to_vec(), source);
            match spare.expect("the evicted storage is still there") {
                LineStorage::Flat(cells) => {
                    assert_eq!((index, cells.len(), cells.capacity()), (0, 0, 80));
                }
                LineStorage::Trimmed { cells, .. } => assert_eq!((index, cells.len()), (1, 0)),
                LineStorage::Cluster(_) => assert_eq!(index, 2),
                LineStorage::Packed { .. } | LineStorage::Colored(_) => {
                    panic!("no evicted row was stored as codes")
                }
            }
        }
    }
}

/// Resize `line` and the plain list of cells `oracle` the same way, and compare them.
fn resize_both(line: &mut Line, oracle: &mut Vec<Cell>, width: usize, fill: Cell) {
    oracle.resize(width, fill.clone());
    if let Some(edge) = oracle.last_mut().filter(|cell| cell.flags.contains(CellFlags::WIDE)) {
        *edge = fill.clone();
    }
    line.resize(width, fill);
    assert_eq!(&line.to_vec(), oracle, "{width} columns");
    let fat: usize = oracle_payloads(oracle);
    assert_eq!(line.fat_attribute_bytes(), fat, "{width} columns: payloads");
}

/// Rare-attribute bytes of the distinct cells in `cells`, each of which owns a different link.
fn oracle_payloads(cells: &[Cell]) -> usize {
    let mut links: Vec<_> = cells.iter().filter(|cell| cell.has_fat()).collect();
    links.sort_by_key(|cell| cell.hyperlink().map(|link| link.0));
    links.dedup();
    links.into_iter().map(Cell::rare_heap_bytes).sum()
}

/// Every cut through an ejected row, then growth by a default or a styled pad, reads like the flat
/// row: a cut wide pair leaves the pad and not half a character, and removed links free their boxes.
#[test]
fn an_ejected_row_clips_and_grows_like_its_cells() {
    let mut cells: Vec<Cell> = wide_pairs(3, Color::Default).collect();
    cells.extend([plain('b'), rich(1, true), rich(2, false), plain('c')]);
    cells.extend(wide_pairs(1, Color::Indexed(5)));
    let source = padded(cells, 60);
    let mut line = Line::from_flat(source.clone());
    assert!(line.pack_for_history(&mut None).is_some());
    let styled = Cell::plain('.', Color::Indexed(1), Color::Default, CellFlags::empty());
    for width in 1..60 {
        for pad in [Cell::default(), plain('!'), styled.clone()] {
            let (mut clipped, mut oracle) = (line.clone(), source.clone());
            resize_both(&mut clipped, &mut oracle, width, pad.clone());
            assert!(clipped.packed(), "{width} columns");
            for next in [width + 5, width + 9, 3] {
                resize_both(&mut clipped, &mut oracle, next, pad.clone());
            }
            // A raw truncate keeps a lead whose second half it cut.
            let mut raw = line.clone();
            raw.truncate(width);
            assert_eq!(raw.to_vec(), source[..width]);
        }
    }
}

/// An ejected row's palette has room for 128 cells. Past that a new pad needs flat storage, while a
/// plain pad, or one the palette holds, does not. The same holds for the pad that repairs a cut pair.
#[test]
fn a_full_ejected_palette_grows_and_repairs_without_a_wrong_code() {
    let pad = |index: usize| {
        Cell::plain('p', Color::Indexed(index as u8), Color::Default, CellFlags::empty())
    };
    let mut cells: Vec<Cell> = words().chain((0..PALETTE - 2).map(pad)).collect();
    cells.extend(wide_pairs(1, Color::Default));
    let mut oracle = padded(cells, 100);
    let mut line = Line::from_flat(oracle.clone());
    assert!(line.pack_for_history(&mut None).is_some());
    for index in 0..64 {
        let width = oracle.len() + 2;
        resize_both(&mut line, &mut oracle, width, pad(PALETTE + index));
    }
    assert_eq!(packed(&line).cells.len(), 128);
    assert_eq!(packed(&line).codes.last(), Some(&255));

    let edge = oracle.iter().position(|cell| cell.flags.contains(CellFlags::WIDE)).unwrap();
    let width = oracle.len();
    for (next, fill, stays_packed) in [
        (width + 3, plain('!'), true),
        (width + 3, pad(3), true),
        (width + 3, pad(200), false),
        (edge + 1, pad(3), true),
        (edge + 1, pad(200), false),
        (edge + 2, pad(200), true),
    ] {
        let (mut line, mut oracle) = (line.clone(), oracle.clone());
        resize_both(&mut line, &mut oracle, next, fill.clone());
        assert_eq!(line.packed(), stays_packed, "{next} columns with {fill:?}");
        assert_eq!(line.storage().is_flat(), !stays_packed);
    }
}
