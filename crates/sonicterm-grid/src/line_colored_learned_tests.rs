//! Styles beyond the palette: when one gets a block, and that its codes name exactly its cells. The tables are
//! shared by the whole process, so each test has colors of its own.

use super::*;

fn blank(fg: Color, bg: Color, flags: CellFlags) -> Cell {
    Cell::plain(' ', fg, bg, flags)
}

/// Show `run` as often as a style must be seen, and once more to let it in.
fn show(run: &[Cell]) {
    for _ in 0..=SIGHTINGS {
        count(run);
    }
}

/// A program's own style is worth a block only once it keeps coming back.
#[test]
fn a_style_gets_a_block_after_enough_sightings_and_keeps_it() {
    let _learning = allow_learning();
    let style = blank(Color::Rgb(1, 1, 1), Color::Default, CellFlags::empty());
    let run = [style.clone(), style.clone()];
    for _ in 0..SIGHTINGS {
        count(&run);
    }
    assert_eq!(first_code_of(&style), None);
    count(&run);
    let code = first_code_of(&style);
    assert!(code.is_some());
    show(&run);
    assert_eq!(first_code_of(&style), code);
}

/// A block is never given back, so the many colors of a gradient must not get any, wherever in the row it
/// starts and however wide its steps are. Each of these patterns comes back often enough to look lasting.
#[test]
fn no_shape_of_gradient_gets_a_block() {
    let _learning = allow_learning();
    let color = |column: usize, pattern: u8| Color::Rgb(column as u8, 200, pattern);
    for (pattern, start, step) in [(1, 0, 1), (2, 17, 1), (3, 70, 1), (4, 0, 2), (5, 30, 2)] {
        let row: Vec<_> = (0..120usize)
            .map(|column| column.max(start) / step)
            .map(|place| blank(color(place, pattern), Color::Default, CellFlags::empty()))
            .collect();
        (0..100).for_each(|_| count(&row));
        let known = row.iter().skip(start + step).filter(|cell| first_code_of(cell).is_some());
        assert_eq!(known.count(), 0, "from column {start} in steps of {step}");
    }
}

/// A heatmap whose every color occurs once must not get a block either, whichever channels change. That fails
/// when some part of a color does not reach the counters, because then many colors count as one.
#[test]
fn colors_that_never_come_back_get_no_block_in_any_channel() {
    let _learning = allow_learning();
    let taken = || OWNERS.iter().filter(|owner| owner.load(Ordering::Acquire) != 0).count();
    let before = taken();
    let channels = |across: u8, down: u8, order: usize| match order {
        0 => Color::Rgb(across, 75, down),
        1 => Color::Rgb(75, across, down),
        _ => Color::Rgb(down, 75, across),
    };
    for order in 0..3 {
        for (down, across) in
            (0..100u8).flat_map(|down| (0..120u8).map(move |across| (down, across)))
        {
            let color = channels(across, down, order);
            count(&[blank(color, Color::Default, CellFlags::empty())]);
            count(&[blank(Color::Default, color, CellFlags::empty())]);
            count(&[blank(color, color, CellFlags::empty())]);
        }
    }
    assert_eq!(taken(), before);
}

/// A theme has styles that are rare next to the others. Each must still get its block, because the common
/// ones stop counting once they have theirs.
#[test]
fn a_rare_style_of_a_theme_gets_its_block_too() {
    let _learning = allow_learning();
    let style = |blue| blank(Color::Rgb(4, 4, blue), Color::Default, CellFlags::empty());
    // Style 0 is in every row, style 1 in every second one, and the last in one of 1024.
    for row in 1..40_000u32 {
        count(&[style(row.trailing_zeros().min(10) as u8)]);
    }
    assert!((0..=10).all(|blue| first_code_of(&style(blue)).is_some()));
}

/// A flag that no style number has room for would be lost in the block's cells.
#[test]
fn a_style_with_an_unknown_flag_gets_no_block() {
    let _learning = allow_learning();
    for flags in [CellFlags::OVERLINE, CellFlags::from_bits_retain(CellFlags::all().bits() + 1)] {
        let style = blank(Color::Rgb(5, 5, 5), Color::Default, flags);
        show(std::slice::from_ref(&style));
        assert_eq!(first_code_of(&style), None, "{flags:?}");
    }
}

/// A code is worth storing only if it names exactly the cell it replaced, so styles that differ in one color
/// or flag must never share a block.
#[test]
fn every_learned_code_names_its_own_cell() {
    let _learning = allow_learning();
    let color = Color::Rgb(2, 250, 129);
    let styles = [
        blank(color, Color::Default, CellFlags::empty()),
        blank(Color::Default, color, CellFlags::empty()),
        blank(color, color, CellFlags::empty()),
        blank(color, Color::Indexed(255), CellFlags::empty()),
        blank(color, Color::Default, CellFlags::BOLD | CellFlags::UNDERLINE),
        blank(color, Color::Default, CellFlags::PROMPT_INPUT),
    ];
    for style in &styles {
        show(&[style.clone(), style.clone()]);
        let first = first_code_of(style).expect("a style that comes back gets a block");
        for (offset, character) in (' '..='~').enumerate() {
            let expected = Cell::plain(character, style.fg, style.bg, style.flags);
            assert_eq!(*cell(first + offset as u16), expected);
        }
    }
}

/// Half of a wide pair must stay with its other half, so it never becomes a code.
#[test]
fn half_of_a_wide_pair_has_no_code() {
    let _learning = allow_learning();
    let half = blank(Color::Rgb(3, 3, 3), Color::Default, CellFlags::WIDE_CONT);
    show(&[half.clone(), half.clone()]);
    assert_eq!(first_code_of(&half), None);
}

/// The last code of the last block must still be a two-byte number, and a style's flags must fit its bits.
#[test]
fn all_blocks_have_codes_within_the_documented_room() {
    assert!(usize::from(FIRST_LEARNED_CODE) + BLOCKS * CHARACTERS <= usize::from(u16::MAX) + 1);
    assert!(BLOCKS * size_of::<[Cell; CHARACTERS]>() <= 1 << 20);
    assert!(FLAGS.bits() <= 0x7ff);
}
