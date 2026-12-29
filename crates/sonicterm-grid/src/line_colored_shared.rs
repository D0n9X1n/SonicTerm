//! Cells of characters that no style's block has: letters outside ASCII, wide characters, and letters with
//! combining marks, all in the default style.
//!
//! A text in Chinese, Thai or Cyrillic uses the same few thousand of them again and again, and each costs a row
//! 24 bytes, and 64 more for its marks. Here every such cell is stored once for all rows of all panes, and a row
//! names it with two bytes. There is room for [`CELLS`] cells, and none is ever given up, because a row somewhere
//! may still name it. So a cell must first be seen [`SIGHTINGS`] times within [`WINDOW`] cells that have no place
//! yet. Those of a language soon are. Random characters hardly ever are.

use std::sync::{
    atomic::{AtomicU32, AtomicU8, Ordering},
    OnceLock,
};

use super::{Cell, CellFlags, Color, FIRST_SHARED_CODE};

/// All codes from [`FIRST_SHARED_CODE`] on.
const CELLS: usize = u16::MAX as usize + 1 - FIRST_SHARED_CODE as usize;
/// Places tried for one cell, from the one its hash names, before it counts as having no room.
const PROBES: usize = 8;
/// How often a cell must appear among [`WINDOW`] cells without a place before it gets one.
const SIGHTINGS: u8 = 4;
/// After this many cells without a place, all counting starts again.
const WINDOW: u32 = 8192;
/// Counters of those appearances: so many that different cells hardly ever reach [`SIGHTINGS`] together.
const COUNTERS: usize = 8 * WINDOW as usize;
/// Each cell with its key beside it, so that comparing keys does not follow the cell to its marks.
static TABLE: [OnceLock<(Key, Cell)>; CELLS] = [const { OnceLock::new() }; CELLS];
static SEEN: [AtomicU8; COUNTERS] = [const { AtomicU8::new(0) }; COUNTERS];
/// Cells without a place counted so far in this window.
static MISSES: AtomicU32 = AtomicU32::new(0);

/// The flags of either half of a wide character.
const WIDE: CellFlags = CellFlags::WIDE.union(CellFlags::WIDE_CONT);

/// Whether `cell` is one that no style's block can have, whatever its style.
#[inline]
pub(in crate::line) fn outside_styles(cell: &Cell) -> bool {
    !(' '..='~').contains(&cell.ch) || cell.flags.intersects(WIDE) || cell.has_fat()
}

/// What tells a cell of this table from every other: its character, which half of a wide one it is, and its
/// marks.
type Key = (char, CellFlags, [u64; 3]);

/// `cell`'s key, unless it has a style, a link or long marks, which no other row is likely to share. That also
/// bounds what the table can hold for good.
#[inline]
fn key_of(cell: &Cell) -> Option<Key> {
    let plain = cell.fg == Color::Default
        && cell.bg == Color::Default
        && cell.flags.difference(WIDE).is_empty();
    plain.then(|| cell.marks_key()).flatten().map(|marks| (cell.ch, cell.flags, marks))
}

/// The code of `cell`, if it has a place. One that has none is counted, and gets it when it was seen often
/// enough.
// Ordering: `seen`, SEEN and MISSES are Relaxed counts that only decide when a cell is let in.
pub(in crate::line) fn code_of(cell: &Cell) -> Option<u16> {
    #[cfg(test)]
    if !super::learned::learning() {
        // When: learning is off, this test fixes the form of its rows, which other tests must not decide.
        return None;
    }
    let key = key_of(cell)?;
    let hash = hash_of(key);
    let (place, known) = place_of(key, hash)?;
    if known {
        // When: the cell is `known`, its place is its code.
        return Some(FIRST_SHARED_CODE + place as u16);
    }
    if MISSES.fetch_add(1, Ordering::Relaxed) >= WINDOW {
        // Cells that did not come back often enough start again.
        MISSES.store(0, Ordering::Relaxed);
        SEEN.iter().for_each(|seen| seen.store(0, Ordering::Relaxed));
    }
    let seen = &SEEN[(hash >> 32) as usize % COUNTERS];
    if seen.fetch_add(1, Ordering::Relaxed) + 1 < SIGHTINGS {
        // When: `seen` is still short of SIGHTINGS, the cell keeps its own copy for now.
        return None;
    }
    // Another thread can take the place first. Its cell is this one, or this one asks again next time.
    let kept = TABLE[place].get_or_init(|| (key, cell.clone()));
    (kept.0 == key).then_some(FIRST_SHARED_CODE + place as u16)
}

/// The first place that has the cell of `key`, or that is free: no later one can have it then. The second value
/// tells which. `None` when other cells hold every place it can have.
#[inline]
fn place_of(key: Key, hash: u64) -> Option<(usize, bool)> {
    let first = hash as usize % CELLS;
    (first..first + PROBES).map(|place| place % CELLS).find_map(|place| match TABLE[place].get() {
        Some(known) => (known.0 == key).then_some((place, true)),
        None => Some((place, false)),
    })
}

/// The code of a letter with marks in the default style, if its cell has a place. Unlike [`code_of`] this counts
/// nothing, so a caller that gives a row up leaves it to be counted once, when it is written.
#[inline]
pub(super) fn known_code(letter: char, marks: [u64; 3]) -> Option<u16> {
    let key = (letter, CellFlags::empty(), marks);
    let (place, known) = place_of(key, hash_of(key))?;
    known.then_some(FIRST_SHARED_CODE + place as u16)
}

/// Count what `cells` lacks after a row turned out to lack a code, so that a text is known after it came back
/// a few times, and not one character at a time.
pub(super) fn note<'cell>(cells: impl IntoIterator<Item = &'cell Cell>) {
    for cell in cells.into_iter().filter(|cell| outside_styles(cell)) {
        let _ = code_of(cell);
    }
}

/// Heap bytes that the marks in the table own.
pub(super) fn heap_bytes() -> usize {
    TABLE.iter().filter_map(OnceLock::get).map(|(_, cell)| cell.rare_heap_bytes()).sum()
}

/// The cell that `code` names.
#[inline]
pub(super) fn cell(code: u16) -> &'static Cell {
    // A code exists only once its place is filled, so the fallback cannot be reached.
    TABLE[usize::from(code - FIRST_SHARED_CODE)]
        .get()
        .map_or_else(|| crate::line::line_packed::ascii_cell(b' '), |(_, cell)| cell)
}

/// A number in which every bit of a key counts.
#[inline]
fn hash_of((character, flags, marks): Key) -> u64 {
    let start = u64::from(flags.bits()) << 32 | u64::from(u32::from(character));
    let mix = |state: u64, value: u64| {
        let product = (state ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        product ^ product >> 32
    };
    marks.into_iter().fold(mix(start, 0), mix)
}

/// Forget the sightings of other tests; the caller holds the guard of `learned::allow_learning`.
// Ordering: `seen`, SEEN and MISSES are Relaxed counts, and the guard orders one test after another.
#[cfg(test)]
pub(super) fn restart_counting() {
    MISSES.store(0, Ordering::Relaxed);
    SEEN.iter().for_each(|seen| seen.store(0, Ordering::Relaxed));
}

#[cfg(test)]
#[path = "line_colored_shared_tests.rs"]
mod line_colored_shared_tests;
