//! Cells of the styles that programs use beyond the palette: 24-bit colors, backgrounds, underlines.
//!
//! A program that prints such styles prints the same few again and again: a syntax theme has some dozen.
//! Each gets a block with a cell for every character, which all rows of all panes share. There is room for
//! [`BLOCKS`] styles, about half a megabyte when all are taken, and no block is ever given up, because a row
//! somewhere may still name it. So a style must first be seen [`SIGHTINGS`] times within [`WINDOW`] runs of
//! styles that have no block yet. The styles of a theme are: each one that gets its block leaves a larger share
//! to the rest. A color gradient has a new style at every step, and none of them ever has that share.

use std::sync::{
    atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering},
    OnceLock,
};

use super::{
    Cell, CellFlags, Color, CHARACTERS, FIRST_CHARACTER, FIRST_LEARNED_CODE, FIRST_SHARED_CODE,
};

type Block = Box<[Cell; CHARACTERS]>;

/// As many styles as the codes up to the shared characters' can name.
const BLOCKS: usize = (FIRST_SHARED_CODE - FIRST_LEARNED_CODE) as usize / CHARACTERS;
/// Blocks tried for one style, from the one its hash names, before it counts as having no room.
const PROBES: usize = 8;
/// How often a style must appear among [`WINDOW`] runs before it gets a block.
const SIGHTINGS: u8 = 32;
/// After this many runs of styles without a block, all counting starts again.
const WINDOW: u32 = 1024;
/// Counters of those appearances. A window has no more runs than counters, so styles that share one hardly
/// ever reach [`SIGHTINGS`] together.
const COUNTERS: usize = WINDOW as usize;
/// The flags a style can have here: all but the overline, for which its number has no bit left.
const FLAGS: CellFlags =
    CellFlags::all().difference(CellFlags::OVERLINE).difference(CellFlags::NARROWED);

/// The style each block belongs to, or zero.
static OWNERS: [AtomicU64; BLOCKS] = [const { AtomicU64::new(0) }; BLOCKS];
static CELLS: [OnceLock<Block>; BLOCKS] = [const { OnceLock::new() }; BLOCKS];
static SEEN: [AtomicU8; COUNTERS] = [const { AtomicU8::new(0) }; COUNTERS];
/// Rows that lacked a code.
static ROWS: AtomicU32 = AtomicU32::new(0);
/// Runs counted so far in this window.
static RUNS: AtomicU32 = AtomicU32::new(0);

/// A color in 26 bits.
fn color_bits(color: Color) -> u64 {
    match color {
        Color::Default => 0,
        Color::Indexed(index) => 1 << 24 | u64::from(index),
        Color::Rgb(red, green, blue) => {
            2 << 24 | u64::from(red) << 16 | u64::from(green) << 8 | u64::from(blue)
        }
    }
}

/// `cell`'s colors and flags as one number that is never zero, unless it has a flag outside [`FLAGS`], which
/// the number has no room for.
fn style_bits(cell: &Cell) -> Option<u64> {
    const USED: u64 = 1 << 63;
    FLAGS.contains(cell.flags).then(|| {
        USED | u64::from(cell.flags.bits()) << 52 | color_bits(cell.bg) << 26 | color_bits(cell.fg)
    })
}

/// The blocks a style can be in, in the order they are tried.
fn places(style: u64) -> impl Iterator<Item = usize> {
    // The high half of the product spreads the hash over the blocks without a division.
    let first = ((u64::from(hash_of(style)) * BLOCKS as u64) >> 32) as usize;
    (first..first + PROBES).map(|block| block.checked_sub(BLOCKS).unwrap_or(block))
}

/// A number in which every bit of `style` counts. A product carries a bit only upwards, so the high half, the
/// background's red and the flags, is folded down first; the second round spreads neighbouring colors.
#[inline]
fn hash_of(style: u64) -> u32 {
    let folded = (style ^ style >> 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((folded ^ folded >> 32).wrapping_mul(0xd6e8_feb8_6659_fd93) >> 32) as u32
}

/// The code of the first character in `cell`'s style, if the style has a block.
// Ordering: OWNERS loads Acquire, pairing with the claim in `claim`.
pub(super) fn first_code_of(cell: &Cell) -> Option<u16> {
    let style = style_bits(cell)?;
    for block in places(style) {
        let owner = OWNERS[block].load(Ordering::Acquire);
        if owner == style {
            // When: owner is this style, `note` gave it this block and no other.
            return Some(FIRST_LEARNED_CODE + (block * CHARACTERS) as u16);
        }
        if owner == 0 {
            // When: owner is zero, `note` would have used this block before any later one.
            return None;
        }
    }
    None
}

/// Take one in four of the rows that lack a code into account: counting costs time, and a sample shows as well
/// what keeps coming back. A program's styles stop costing anything once they are known.
// Ordering: ROWS is a Relaxed count that only picks the rows to count.
pub(super) fn note(cells: &[Cell]) {
    #[cfg(test)]
    if !LEARNING.get() {
        // When: LEARNING is off, this test fixes the form of its rows, which other tests must not decide.
        return;
    }
    // Multiples of the golden ratio pick rows at uneven steps, so output that repeats every few rows
    // cannot keep one of them out of the sample.
    if ROWS.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9) >> 30 == 0 {
        count(cells);
    }
}

/// Count each style in `cells`, and give a block to one seen often enough.
// Ordering: SEEN, `seen` and RUNS are Relaxed counts that only decide when a style is let in.
fn count(cells: &[Cell]) {
    for run in cells
        .chunk_by(|cell, next| cell.fg == next.fg && cell.bg == next.bg && cell.flags == next.flags)
    {
        let half = run[0].flags.intersects(CellFlags::WIDE | CellFlags::WIDE_CONT);
        let Some(style) = style_bits(&run[0]).filter(|_| !half) else {
            // When: style_bits has none or `run` is half of a wide pair, it can have no block.
            continue;
        };
        if super::style_of(&run[0]).is_some() {
            // When: style_of finds the style, it needs no block and takes no share from the others.
            continue;
        }
        if RUNS.fetch_add(1, Ordering::Relaxed) >= WINDOW {
            // Styles that did not come back often enough start again.
            RUNS.store(0, Ordering::Relaxed);
            for seen in &SEEN {
                seen.store(0, Ordering::Relaxed);
            }
        }
        // A style that found no room counts on and wraps, which changes nothing.
        if SEEN[hash_of(style) as usize % COUNTERS].fetch_add(1, Ordering::Relaxed) >= SIGHTINGS {
            claim(style);
        }
    }
}

/// Give `style` the first free block it can have, if any is left.
// Ordering: OWNERS is claimed AcqRel, so that a reader that sees the claim can find the cells. A claim that
// loses to another style reads the winner Acquire.
fn claim(style: u64) {
    for block in places(style) {
        let claimed = OWNERS[block].compare_exchange(0, style, Ordering::AcqRel, Ordering::Acquire);
        if claimed.is_ok() || claimed == Err(style) {
            // When: `claimed` leaves this style the block, make its cells now: reading must not allocate.
            // Another style would keep it for good, and the next block may be free.
            CELLS[block].get_or_init(|| cells_of(style));
            return;
        }
    }
}

/// The cell `code` stands for. A reader that sees a claim before its cells makes the same ones.
// Ordering: OWNERS loads Acquire; whoever holds a code saw the claim, which never changes.
pub(super) fn cell(code: u16) -> &'static Cell {
    let index = usize::from(code - FIRST_LEARNED_CODE);
    let block = index / CHARACTERS;
    let cells = CELLS[block].get_or_init(|| cells_of(OWNERS[block].load(Ordering::Acquire)));
    &cells[index % CHARACTERS]
}

/// Every character in the style that [`style_bits`] made `style` from.
fn cells_of(style: u64) -> Block {
    let color = |bits: u64| match (bits >> 24) & 3 {
        0 => Color::Default,
        1 => Color::Indexed(bits as u8),
        _ => Color::Rgb((bits >> 16) as u8, (bits >> 8) as u8, bits as u8),
    };
    let (fg, bg) = (color(style), color(style >> 26));
    // The bit above the flags marks a used number, and must not read as a flag.
    let flags = CellFlags::from_bits_truncate((style >> 52) as u16) & FLAGS;
    Box::new(std::array::from_fn(|index| {
        let character = char::from((FIRST_CHARACTER as usize + index) as u8);
        Cell::plain(character, fg, bg, flags)
    }))
}

#[cfg(test)]
thread_local! {
    /// Whether this test's styles may get blocks. The tables are shared by the whole process.
    static LEARNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Heap bytes of the blocks given so far.
pub(super) fn heap_bytes() -> usize {
    CELLS.iter().filter(|block| block.get().is_some()).count() * size_of::<[Cell; CHARACTERS]>()
}

/// Whether the calling test lets its cells into the tables.
#[cfg(test)]
pub(super) fn learning() -> bool {
    LEARNING.get()
}

/// Let the calling test's styles get blocks while it holds the guard. One test at a time counts, from zero,
/// or the runs of another could end its window early.
// Ordering: `seen` and RUNS are Relaxed counts, and the guard orders one test after another.
#[cfg(test)]
pub(super) fn allow_learning() -> std::sync::MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A failed test must not fail the others.
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    LEARNING.set(true);
    RUNS.store(0, Ordering::Relaxed);
    SEEN.iter().for_each(|seen| seen.store(0, Ordering::Relaxed));
    super::shared::restart_counting();
    guard
}

#[cfg(test)]
#[path = "line_colored_learned_tests.rs"]
mod line_colored_learned_tests;
