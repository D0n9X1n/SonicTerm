//! Comparing, writing and releasing copies of a row's fill, the cell its blank end repeats.
//!
//! A cell without rare attributes owns nothing, so these copy it bitwise instead of cloning it.

use super::Cell;

#[cfg(test)]
thread_local! {
    // Count the cells an eject reads to find a row's blank end, apart from concurrent tests.
    pub(crate) static FILL_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one cell read by an eject scan. Only this crate's unit tests pay for it.
#[inline(always)]
pub(super) fn count_comparison() {
    #[cfg(test)]
    FILL_COMPARISONS.set(FILL_COMPARISONS.get() + 1);
}

/// Whether `cell` equals `fill`, deciding on the plain fields when neither carries a rare-attribute box.
///
/// Equal to `cell == fill`, but the eject scans call it on every trailing blank of a history row, and
/// the derived comparison is not inlined across crates because it may compare the boxed attributes.
#[inline]
pub(crate) fn same_as_fill(cell: &Cell, fill: &Cell) -> bool {
    count_comparison();
    if !cell.has_fat() && !fill.has_fat() {
        // When: neither cell has rare attributes, the plain fields decide equality.
        return cell.ch == fill.ch
            && cell.fg == fill.fg
            && cell.bg == fill.bg
            && cell.flags == fill.flags;
    }
    cell == fill
}

/// Extend `cells` to `cols` copies of `fill`.
pub(crate) fn fill_to(cells: &mut Vec<Cell>, cols: usize, fill: Cell) {
    let start = cells.len();
    if fill.has_fat() || start >= cols {
        // When: `fill` has_fat, every copy needs its own box; a full row only drops its excess.
        cells.resize(cols, fill);
        return;
    }
    cells.reserve(cols - start);
    // SAFETY: the reservation holds `cols` cells, `fill` owns no box, so bitwise copies duplicate no owner,
    // and every slot below the new length is written before `set_len` publishes it.
    unsafe {
        let base = cells.as_mut_ptr();
        for column in start..cols {
            std::ptr::copy_nonoverlapping(&fill, base.add(column), 1);
        }
        cells.set_len(cols);
    }
}

/// Copy `template` over `cell`. Neither owns rare attributes.
#[inline(always)]
pub(crate) fn stamp_cell(cell: &mut Cell, template: &Cell) {
    debug_assert!(!cell.has_fat() && !template.has_fat());
    // SAFETY: the borrows are distinct cells and neither owns a box, so none is leaked or shared.
    unsafe { std::ptr::copy_nonoverlapping(template, cell, 1) }
}

/// Overwrite the first `count` cells, without dropping them, with the row's fill. Every cell from
/// `count` on, or at least the last one, is the fill.
///
/// # Safety
/// The fill owns no rare attributes, and any owned by the first `count` cells moved elsewhere.
// SAFETY: callers move every box out of the first `count` cells and pass a plain fill.
pub(crate) unsafe fn refill_prefix(cells: &mut [Cell], count: usize) {
    debug_assert!(!cells.last().is_some_and(Cell::has_fat));
    let len = cells.len();
    let mut remaining = count.min(len.saturating_sub(1));
    while remaining > 0 {
        // Everything from `remaining` on is fill, so each pass can double what is known.
        let block = remaining.min(len - remaining);
        // SAFETY: `block` is at most `remaining` and `len - remaining`, so both ranges are in bounds and
        // disjoint; the fill owns no box, so a bitwise copy duplicates no owner.
        unsafe {
            let base = cells.as_mut_ptr();
            std::ptr::copy_nonoverlapping(base.add(remaining), base.add(remaining - block), block);
        }
        remaining -= block;
    }
}

/// Move the first `count` cells and one fill out, leaving a buffer of fill copies.
pub(super) fn take_trimmed(cells: &mut Vec<Cell>, count: usize) -> Option<Vec<Cell>> {
    let mut taken = Vec::with_capacity(count + 1);
    let fill = cells.pop()?;
    if fill.has_fat() || cells.len() <= count {
        // When: `fill` has_fat or `cells` leaves it no second copy, move the cells one by one.
        if count <= cells.len() - count {
            // Each removed prefix cell can be replaced by an equal tail copy. Taking them in
            // ascending order preserves the prefix without sliding the fill.
            for column in 0..count {
                taken.push(cells.swap_remove(column));
            }
        } else {
            // The remaining fill is shorter than the prefix, so it cannot cover it.
            taken.extend(cells.drain(..count));
        }
    } else {
        // When: `fill` is plain and repeated, the prefix can move out as plain memory.
        // SAFETY: `taken` has room for `count + 1` cells and `cells` holds more than `count`. The prefix
        // moves out bitwise, boxes included, and `refill_prefix` overwrites what is left without a drop.
        unsafe {
            std::ptr::copy_nonoverlapping(cells.as_ptr(), taken.as_mut_ptr(), count);
            taken.set_len(count);
            refill_prefix(cells, count);
        }
    }
    taken.push(fill);
    Some(taken)
}
