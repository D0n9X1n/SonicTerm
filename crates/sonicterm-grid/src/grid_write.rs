use super::*;
use crate::line::{character_columns, TextRun};

/// The length of the leading run of printable ASCII (`0x20` to `0x7e`) in `bytes`.
#[must_use]
#[inline]
pub fn printable_ascii_len(bytes: &[u8]) -> usize {
    let printable = |byte: &u8| (0x20..=0x7e).contains(byte);
    let mut length = 0;
    // Whole blocks are checked without a branch per byte, which the compiler can vectorize.
    for block in bytes.as_chunks::<16>().0 {
        if !block.iter().fold(true, |all, byte| all & printable(byte)) {
            // When: `block` holds a byte that is not printable, the scan below finds which one.
            break;
        }
        length += block.len();
    }
    let rest = &bytes[length..];
    length + rest.iter().position(|byte| !printable(byte)).unwrap_or(rest.len())
}

/// How a run may replace the cells under it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Overwrite {
    /// One of them is half of a wide pair, whose other half needs a repair.
    Repair,
    /// One of them owns rare attributes, which the write must drop.
    Dropping,
    /// They own nothing, so a write can copy over them.
    Copying,
}

/// The cells a run of text is written to, and how.
struct CellRun<'cells> {
    /// The row from the run's first column on, as far as the text can reach.
    cells: &'cells mut [Cell],
    /// Columns from the run's first to the end of the row.
    room: usize,
    /// A combining mark may join a character in the last column.
    margin_marks: bool,
    /// A blank in the run's colors and flags.
    style: &'cells Cell,
}

/// What [`CellRun::write`] did.
#[derive(Default)]
struct WrittenRun {
    /// Columns filled.
    column: usize,
    /// Bytes of the text taken.
    taken: usize,
    /// Characters taken, combining marks included.
    writes: u64,
    /// The last character taken.
    last: Option<char>,
    /// A cell got a combining mark, and so a box.
    boxed: bool,
}

impl CellRun<'_> {
    /// Write the leading characters of `text` that need neither a wrap nor another cell's help.
    /// `DROPPING` says that a replaced cell can own rare attributes.
    #[inline]
    fn write<const DROPPING: bool>(self, text: &str, buffers: &mut RowBuffers) -> WrittenRun {
        let Self { cells, room, margin_marks, style } = self;
        let wide = |half| Cell::plain(' ', style.fg, style.bg, style.flags | half);
        let (lead, follower) = (wide(CellFlags::WIDE), wide(CellFlags::WIDE_CONT));
        let put = |buffers: &mut RowBuffers, slot: &mut Cell, template: &Cell| {
            if DROPPING {
                buffers.replace(slot, template.clone());
            } else {
                // When: DROPPING is false, the replaced cell owns nothing.
                crate::line::stamp_cell(slot, template);
            }
        };
        let mut run = WrittenRun::default();
        for character in text.chars() {
            let width = character_columns(character);
            if width == 2 {
                // When: `width` is two, a lead and its follower are written together.
                let Some([first, second]) = cells.get_mut(run.column..run.column + 2) else {
                    // When: get_mut finds no two columns, only the scalar writer may wrap or clip.
                    break;
                };
                put(buffers, first, &lead);
                first.ch = character;
                put(buffers, second, &follower);
            } else if width == 1 {
                // When: `width` is one, the character fills one cell.
                let Some(slot) = cells.get_mut(run.column) else {
                    // When: get_mut finds no column, only the scalar writer may wrap.
                    break;
                };
                put(buffers, slot, style);
                slot.ch = character;
            } else if width == 0 && run.column > 0 && (run.column < room || margin_marks) {
                // When: `width` is zero, the mark joins the cell this run just wrote.
                let mut index = run.column - 1;
                if cells[index].flags.contains(CellFlags::WIDE_CONT) {
                    index -= 1;
                }
                if !buffers.append_mark(&mut cells[index], character) {
                    // When: append_mark finds the cluster full, the scalar writer drops the mark.
                    break;
                }
                run.boxed = true;
            } else {
                // When: `width` is neither, or a mark would come after a newer stamp, only the scalar
                // writer may combine, clip or keep the stamps in order.
                break;
            }
            run.column += width;
            run.taken += character.len_utf8();
            run.writes += 1;
            run.last = Some(character);
        }
        run
    }
}

/// What columns `[start, end)` of a flat `line` allow. Columns in the row's known blank end repeat
/// one cell, so only one of them is read.
fn overwrite_kind(line: &Line, cells: &[Cell], start: usize, end: usize) -> Overwrite {
    if line.plain() {
        // When: every cell is known to be plain, none is wide or owns anything.
        return Overwrite::Copying;
    }
    let wide = CellFlags::WIDE | CellFlags::WIDE_CONT;
    let read_end = end.min(line.tail_start().max(start));
    let blank = &cells[read_end.max(end.saturating_sub(1))..end];
    let (mut any_wide, mut any_owner) = (false, false);
    for cell in cells[start..read_end].iter().chain(blank) {
        any_wide |= cell.flags.intersects(wide);
        any_owner |= cell.has_fat();
    }
    match (any_wide, any_owner) {
        (true, _) => Overwrite::Repair,
        (false, true) => Overwrite::Dropping,
        (false, false) => Overwrite::Copying,
    }
}

/// Whether a column of `[start, end)` of a flat `line` is half of a wide pair. Columns in the row's known
/// blank end repeat one cell, so only one of them is read.
fn holds_wide(line: &Line, cells: &[Cell], start: usize, end: usize) -> bool {
    let wide = CellFlags::WIDE | CellFlags::WIDE_CONT;
    let read_end = end.min(line.tail_start().max(start));
    let mut read = cells[start..read_end].iter().chain(&cells[end - 1..end]);
    !line.plain() && read.any(|cell| cell.flags.intersects(wide))
}

/// Whether a run has the default colors and no attributes.
#[inline]
fn is_default_style(fg: Color, bg: Color, flags: CellFlags) -> bool {
    fg == Color::Default
        && bg == Color::Default
        && flags.difference(CellFlags::WIDE | CellFlags::WIDE_CONT).is_empty()
}

/// Append a zero-width character to the cluster of `cell`, or return false when it is full.
pub(crate) fn append_mark(cell: &mut Cell, mark: char) -> bool {
    let held = cell.extras_len();
    if held + mark.len_utf8() > MAX_CELL_EXTRAS_BYTES {
        // When: `held` leaves no room under MAX_CELL_EXTRAS_BYTES, the scalar writer drops the mark.
        return false;
    }
    cell.push_extra(mark);
    true
}

impl Grid {
    /// Write a printable ASCII run that fits on this row without wide-cell repair.
    /// Return false without changing the grid when the scalar writer must handle it.
    pub fn try_put_ascii_run(
        &mut self,
        bytes: &[u8],
        fg: Color,
        bg: Color,
        flags: CellFlags,
    ) -> bool {
        if bytes.is_empty()
            || self.pending_wrap
            || bytes.len() > usize::from(self.cols.saturating_sub(self.cursor.col))
            || printable_ascii_len(bytes) != bytes.len()
        {
            // When: bytes are not a single printable span, leave wrap and controls to the parser.
            return false;
        }
        let row = self.cursor.row;
        let start = usize::from(self.cursor.col);
        let end = start + bytes.len();
        let default_style = is_default_style(fg, bg, flags);
        if self.holds_text(row, default_style) {
            // When: holds_text is true, the row is codes, and stays so only for text like it.
            if default_style && self.visible[usize::from(row)].read().takes_ascii(start, end) {
                // When: takes_ascii allows the run, only its codes are written.
                let stamp = self.stamp_after(bytes.len() as u64);
                let line = self.visible[usize::from(row)].edit();
                line.write_ascii(start, bytes);
                line.set_content_seq(stamp);
                self.finish_run(row, end, bytes.len() as u64);
                return true;
            }
            self.expand_text_row(row);
        }
        let line = self.visible[usize::from(row)].read();
        let crate::line::LineStorage::Flat(cells) = line.storage() else {
            // When: the line is not Flat, let the scalar writer expand it on demand.
            return false;
        };
        let wide = CellFlags::WIDE | CellFlags::WIDE_CONT;
        let flags = flags.difference(wide);
        let plain = default_style;
        let known_plain = line.plain();
        let overwrite = overwrite_kind(line, cells, start, end);
        if overwrite == Overwrite::Repair {
            // When: `overwrite` is Repair, a wide pair in the run can need a neighboring column.
            return false;
        }
        let stamp = self.stamp_after(bytes.len() as u64);
        let line = self.visible[usize::from(row)].edit();
        let (cells, facts) = line.run_cells_mut(start, end);
        if known_plain && plain {
            // Every cell already holds the default rendition, so only its character changes.
            for (cell, &byte) in cells.iter_mut().zip(bytes) {
                cell.ch = char::from(byte);
            }
        } else {
            // When: known_plain or plain is false, the whole rendition is written with each character.
            let template = Cell::plain(' ', fg, bg, flags);
            for (cell, &byte) in cells.iter_mut().zip(bytes) {
                if overwrite == Overwrite::Dropping {
                    // The replaced cell may own rare attributes.
                    self.row_buffers.replace(cell, template.clone());
                } else {
                    // When: `overwrite` is not Dropping, the replaced cell owns nothing.
                    crate::line::stamp_cell(cell, &template);
                }
                cell.ch = char::from(byte);
            }
        }
        line.restore_facts(facts, start, end, plain);
        line.set_content_seq(stamp);
        self.finish_run(row, end, bytes.len() as u64);
        true
    }

    /// [`Self::try_put_ascii_run`] for text with a link, an underline color or an underline style.
    #[allow(clippy::too_many_arguments)]
    pub fn try_put_linked_ascii_run(
        &mut self,
        bytes: &[u8],
        fg: Color,
        bg: Color,
        flags: CellFlags,
        hyperlink: Option<HyperlinkId>,
        underline_style: UnderlineStyle,
        underline_color: Option<Color>,
    ) -> bool {
        if bytes.is_empty()
            || self.pending_wrap
            || bytes.len() > usize::from(self.cols.saturating_sub(self.cursor.col))
            || printable_ascii_len(bytes) != bytes.len()
        {
            // When: bytes are not a single printable span, leave wrap and controls to the parser.
            return false;
        }
        let row = self.cursor.row;
        let start = usize::from(self.cursor.col);
        let end = start + bytes.len();
        self.expand_text_row(row);
        let line = self.visible[usize::from(row)].read();
        let crate::line::LineStorage::Flat(cells) = line.storage() else {
            // When: the line is not Flat, let the scalar writer expand it on demand.
            return false;
        };
        if holds_wide(line, cells, start, end) {
            // When: holds_wide finds half of a wide pair under the run, a neighboring column can need a repair.
            return false;
        }
        let flags = flags.difference(CellFlags::WIDE | CellFlags::WIDE_CONT);
        let plain = Cell::plain(char::from(bytes[0]), fg, bg, flags);
        let stamp = self.stamp_after(bytes.len() as u64);
        let line = self.visible[usize::from(row)].edit();
        let (cells, facts) = line.run_cells_mut(start, end);
        let mut boxed = false;
        if let Some((first, rest)) = cells.split_first_mut() {
            // The others copy the first cell, so a run allocates only the boxes its cells own.
            self.row_buffers.lend_box(first);
            first.reuse_with_link(&plain, hyperlink, underline_style, underline_color);
            for (cell, &byte) in rest.iter_mut().zip(&bytes[1..]) {
                self.row_buffers.lend_box(cell);
                cell.reuse_with(first);
                cell.ch = char::from(byte);
            }
            boxed = first.has_fat();
        }
        line.restore_facts(facts.boxed_if(boxed), start, end, false);
        line.set_content_seq(stamp);
        self.finish_run(row, end, bytes.len() as u64);
        true
    }

    /// Whether `row` is written as text codes. The bottom row becomes one when it is blank and its
    /// first run is `plain`: it is about to scroll away.
    #[inline(always)]
    fn holds_text(&mut self, row: u16, plain: bool) -> bool {
        self.visible[usize::from(row)].read().packed()
            || (plain && self.cursor.col == 0 && row + 1 == self.rows && self.start_text_row(row))
    }

    /// Make a blank `row` an empty text row, or return false for any other row.
    fn start_text_row(&mut self, row: u16) -> bool {
        let slot = &mut self.visible[usize::from(row)];
        if !slot.read().starts_text() {
            // When: starts_text is false, the row has cells to keep.
            return false;
        }
        match slot.unique() {
            Some(line) => line.start_text(&mut self.row_buffers),
            // A view still reads the blank row, so the text gets a row of its own.
            None => *slot = RowSlot::Owned(slot.read().text_like(&mut self.row_buffers)),
        }
        true
    }

    /// Turn text row `row` into cells before a write that codes cannot hold.
    pub(super) fn expand_text_row(&mut self, row: u16) {
        let slot = &mut self.visible[usize::from(row)];
        if !slot.read().packed() {
            // When: `slot` is not packed, it can already be written in place.
            return;
        }
        if let Some(line) = slot.unique() {
            // When: unique holds, no view reads the row and its buffers can be reused.
            line.expand_text(&mut self.row_buffers);
            return;
        }
        // A view still reads the row, so the write gets a copy of its cells.
        *slot = RowSlot::Owned(slot.read().clone_for_write());
    }

    /// The content stamp of a row after `writes` more characters.
    #[inline]
    fn stamp_after(&self, writes: u64) -> u64 {
        self.content_seq.saturating_add(writes).min(MAX_LINE_CONTENT_SEQ)
    }

    /// Account for `writes` characters on `row`, whose line already holds [`Self::stamp_after`]
    /// them, and rest the cursor at column `end`.
    #[inline]
    fn finish_run(&mut self, row: u16, end: usize, writes: u64) {
        // Each graphic advances all three counters. Only the final stamp can
        // be observed, because this span never yields or changes rows.
        self.revision = self.revision.wrapping_add(writes);
        self.content_seq = self.stamp_after(writes);
        self.row_content_seq[usize::from(row)] = self.content_seq;
        self.mark_row_writes(row, writes);
        self.cursor.col = end as u16;
        self.settle_after_run(row);
    }

    /// Start the next row as the wrap a full row owes, so the character after it can join a run.
    /// `fill` blanks a row this exposes. Only for a screen without margins.
    pub fn wrap_pending_line(&mut self, fill: Cell) {
        if self.pending_wrap {
            self.pending_wrap = false;
            if self.autowrap {
                self.wrap_linefeed_with(None, fill);
                self.cursor.col = 0;
            }
        }
    }

    /// [`Self::wrap_pending_line`] when `character` is one that starts the next row. A combining mark
    /// still belongs to the row before it.
    pub fn wrap_pending_text(&mut self, character: char, fill: Cell) {
        if self.pending_wrap && (1..=2).contains(&character_columns(character)) {
            self.wrap_pending_line(fill);
        }
    }

    /// Write the leading characters of `text` that fit on this row without wrapping, combining or
    /// wide-cell repair. Return the bytes taken and the last character written.
    pub fn put_text_run(
        &mut self,
        text: &str,
        fg: Color,
        bg: Color,
        flags: CellFlags,
    ) -> (usize, Option<char>) {
        let row = usize::from(self.cursor.row);
        let start = usize::from(self.cursor.col);
        let cols = usize::from(self.cols);
        if self.pending_wrap || start >= cols {
            // When: pending_wrap is set or `start` is past the row, only the scalar writer may wrap.
            return (0, None);
        }
        let margin_marks = !self.owes_successor_stamp(row);
        let default_style = is_default_style(fg, bg, flags);
        // Text that does not start with ASCII seldom fits codes to its end, so it starts none.
        if self.holds_text(row as u16, false) {
            // When: holds_text is true, the row is codes, and stays so only for text like it.
            let mut run = TextRun::default();
            if default_style && self.visible[row].read().takes_text_at(start) {
                // When: takes_text_at allows it, the run is appended as codes.
                let line = self.visible[row].edit();
                run = line.write_text(start, text, margin_marks, &mut self.row_buffers);
                if !run.full && run.characters == 0 {
                    // When: `run` took no character, the scalar writer owns the next one.
                    return (0, None);
                }
            }
            if run.characters > 0 {
                let stamp = self.stamp_after(run.characters);
                self.visible[row].edit().set_content_seq(stamp);
                self.finish_run(row as u16, start + run.columns, run.characters);
            }
            if run.full || !default_style || run.characters == 0 {
                // The rest of the row needs cells.
                self.expand_text_row(row as u16);
            }
            if run.characters > 0 {
                // When: `run` took characters, the caller asks again for the rest.
                return (run.bytes, run.last);
            }
        }
        let line = self.visible[row].read();
        let crate::line::LineStorage::Flat(cells) = line.storage() else {
            // When: the storage is not Flat, let the scalar writer expand it on demand.
            return (0, None);
        };
        let reach = (start + text.len()).min(cols);
        let overwrite = overwrite_kind(line, cells, start, reach);
        if overwrite == Overwrite::Repair {
            // When: `overwrite` is Repair, a wide pair ahead can need a neighboring column.
            return (0, None);
        }
        let flags = flags.difference(CellFlags::WIDE | CellFlags::WIDE_CONT);
        let line = self.visible[row].edit();
        let (cells, facts) = line.run_cells_mut(start, reach);
        let style = Cell::plain(' ', fg, bg, flags);
        let run = CellRun { cells, room: cols - start, margin_marks, style: &style };
        let written = match overwrite {
            Overwrite::Dropping => run.write::<true>(text, &mut self.row_buffers),
            _ => run.write::<false>(text, &mut self.row_buffers),
        };
        let WrittenRun { column, taken, writes, last, boxed } = written;
        let facts = facts.boxed_if(boxed);
        line.restore_facts(facts, start, start + column, false);
        if writes == 0 {
            // When: `writes` is zero, no cell changed and nothing needs a new stamp.
            return (0, None);
        }
        let stamp = self.stamp_after(writes);
        self.visible[row].edit().set_content_seq(stamp);
        self.finish_run(row as u16, start + column, writes);
        (taken, last)
    }

    /// Whether filling `row` ends the next row's wrap, and so stamps it. A combining mark after that
    /// must stamp `row` later still, which a run that stamps once cannot do.
    fn owes_successor_stamp(&self, row: usize) -> bool {
        self.visible.get(row + 1).is_some_and(|slot| slot.read().soft_wrapped_from_previous())
    }

    /// Rest the cursor after a run on `row`: past a filled row while wrapping, else on its last cell.
    #[inline]
    fn settle_after_run(&mut self, row: u16) {
        let filled = self.cursor.col == self.cols;
        self.wrote_last_column = filled && !self.autowrap;
        if filled {
            self.pending_wrap = self.autowrap;
            self.cursor.col -= u16::from(!self.autowrap);
            self.revoke_successor_wrap(row);
        }
    }

    /// Put a character at cursor, advancing cursor by character width.
    pub fn put_char(&mut self, character: char, fg: Color, bg: Color, flags: CellFlags) {
        self.put_char_linked(character, fg, bg, flags, None);
    }

    /// Put a character at cursor, also tagging the cell(s) with an optional
    /// hyperlink id.
    pub fn put_char_linked(
        &mut self,
        character: char,
        fg: Color,
        bg: Color,
        flags: CellFlags,
        hyperlink: Option<HyperlinkId>,
    ) {
        self.put_char_styled(character, fg, bg, flags, hyperlink, UnderlineStyle::Single, None);
    }

    /// Put a character at cursor with hyperlink and underline metadata.
    ///
    /// The extra underline fields are stored in [`Cell`]'s rare-attribute box
    /// only when they differ from terminal defaults, preserving the normal hot
    /// path for plain cells.
    #[allow(clippy::too_many_arguments)]
    pub fn put_char_styled(
        &mut self,
        character: char,
        fg: Color,
        bg: Color,
        flags: CellFlags,
        hyperlink: Option<HyperlinkId>,
        underline_style: UnderlineStyle,
        underline_color: Option<Color>,
    ) {
        self.put_char_styled_in_region(
            character,
            fg,
            bg,
            flags,
            hyperlink,
            underline_style,
            underline_color,
            None,
            Cell::default(),
        );
    }

    /// Put a styled character at the cursor, wrapping and filling within an optional scroll region.
    #[allow(clippy::too_many_arguments)]
    pub fn put_char_styled_in_region(
        &mut self,
        character: char,
        fg: Color,
        bg: Color,
        flags: CellFlags,
        hyperlink: Option<HyperlinkId>,
        underline_style: UnderlineStyle,
        underline_color: Option<Color>,
        wrap_region: Option<(u16, u16)>,
        wrap_fill: Cell,
    ) {
        // ASCII printable fast-path: every codepoint in 0x20..=0x7E has
        // unicode_width == 1 unconditionally. `UnicodeWidthChar::width`
        // performs a binary search through several MiB of tables — for
        // shell output (overwhelmingly ASCII) this dominates the
        // parser hot path. Skipping it here recovers ~30% of
        // parse_ns_per_byte on bursty scroll workloads.
        let width = if (character as u32) >= 0x20 && (character as u32) <= 0x7E {
            1u16
        } else {
            // When: `character` is outside printable ASCII, look up its Unicode width.
            unicode_width::UnicodeWidthChar::width(character).unwrap_or(1) as u16
        };
        // Zero-width codepoints (ZWJ U+200D, combining marks, etc.) belong to
        // the current grapheme and must not advance the cursor.
        if width == 0 {
            // When: `width == 0`, extend the preceding grapheme without moving the cursor.

            // The shaper has to see it together with the lead character, so it joins the lead cell
            // before the cursor. Where the row has none it is dropped, as other terminals do.
            if let Some(column) = self.previous_lead() {
                self.append_to_lead(column, character);
            }
            return;
        }
        self.put_char_of_width(
            character,
            width,
            fg,
            bg,
            flags,
            hyperlink,
            underline_style,
            underline_color,
            wrap_region,
            wrap_fill,
        );
    }

    /// Put a character that takes `width` columns, which its cluster can make wider than its own.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn put_char_of_width(
        &mut self,
        character: char,
        width: u16,
        fg: Color,
        bg: Color,
        flags: CellFlags,
        hyperlink: Option<HyperlinkId>,
        underline_style: UnderlineStyle,
        underline_color: Option<Color>,
        wrap_region: Option<(u16, u16)>,
        wrap_fill: Cell,
    ) {
        if self.pending_wrap {
            self.pending_wrap = false;
            if self.autowrap {
                self.wrap_linefeed_with(wrap_region, wrap_fill.clone());
                self.cursor.col = 0;
            }
        }
        // A character wider than the grid takes one column, decided before asking whether it fits.
        let mut effective_width = if width > self.cols { 1 } else { width };
        if self.cursor.col + effective_width > self.cols {
            if self.autowrap {
                // Text from before in the skipped column is part of the line, a blank there is not.
                let pads = self.visible[usize::from(self.cursor.row)].read().ends_blank();
                self.wrap_linefeed_with(wrap_region, wrap_fill.clone());
                self.cursor.col = 0;
                let line = self.visible[usize::from(self.cursor.row)].edit();
                if pads && line.soft_wrapped_from_previous() {
                    line.set_wrap_padded();
                }
            } else {
                // When: `self.autowrap` is false on overflow, overwrite the final column.
                self.cursor.col = self.cols.saturating_sub(1);
                effective_width = 1;
            }
        }
        let (row, column) = (self.cursor.row as usize, self.cursor.col as usize);
        let mut clean_flags = flags;
        clean_flags.remove(CellFlags::WIDE | CellFlags::WIDE_CONT | CellFlags::NARROWED);
        if self.insert_mode {
            // The character takes room of its own; the cells it moves past the margin are dropped.
            let blank = Cell::plain(' ', fg, bg, clean_flags);
            self.insert_cells_with(row as u16, column as u16, effective_width.into(), blank);
        }
        let (repair_start, repair_end) =
            self.wide_expanded_range(row, column, usize::from(effective_width));
        self.expand_text_row(row as u16);
        let line = self.visible[row].edit_cells();
        // Skip only cells replaced below: the lead and, for width two, its continuation.
        // A wider cursor advance still needs blanks in any remaining columns.
        let write_end = column + if effective_width == 2 { 2 } else { 1 };
        for index in (repair_start..column).chain(write_end..repair_end) {
            let mut blank = Cell::plain(' ', fg, bg, clean_flags);
            Self::apply_rare_attrs(&mut blank, hyperlink, underline_style, underline_color);
            line.put(index, blank);
        }

        let mut cell_flags = clean_flags;
        cell_flags.set(CellFlags::WIDE, effective_width == 2);
        cell_flags.set(CellFlags::NARROWED, width > self.cols);
        let mut lead = Cell::plain(character, fg, bg, cell_flags);
        Self::apply_rare_attrs(&mut lead, hyperlink, underline_style, underline_color);
        line.put(column, lead);
        if effective_width == 2 && column + 1 < self.cols as usize {
            let mut cont = Cell::plain(' ', fg, bg, clean_flags | CellFlags::WIDE_CONT);
            Self::apply_rare_attrs(&mut cont, hyperlink, underline_style, underline_color);
            line.put(column + 1, cont);
        }
        self.cursor.col += effective_width;
        self.wrote_last_column = self.cursor.col >= self.cols && !self.autowrap;
        if self.cursor.col >= self.cols {
            if self.autowrap {
                self.cursor.col = self.cols;
                self.pending_wrap = true;
            } else {
                // When: `self.autowrap` is false at the right edge, pin the cursor to the last column.
                self.cursor.col = self.cols.saturating_sub(1);
            }
        }
        self.mark_row(row as u16);
        self.content_changed_row(row as u16);
        // Keep the incoming wrap. A write or repair reaching the last column revokes the outgoing one.
        if repair_end.max(column + usize::from(effective_width)) >= usize::from(self.cols) {
            self.revoke_successor_wrap(row as u16);
        }
        self.bump();
    }

    pub(super) fn wide_expanded_range(
        &self,
        row: usize,
        start: usize,
        width: usize,
    ) -> (usize, usize) {
        let cols = self.cols as usize;
        let mut low = start.min(cols);
        let mut high = (start + width).min(cols);
        if low >= high {
            // When: `low >= high`, the requested span cannot intersect a wide pair.
            return (low, high);
        }
        let line = self.visible[row].read();
        if let crate::line::LineStorage::Flat(cells) = line.storage() {
            // When: storage is Flat, its cells tell at once whether the span holds a wide pair at all.
            if !holds_wide(line, cells, low, high) {
                // When: holds_wide finds no half of a pair, none reaches out of the span.
                return (low, high);
            }
        }
        loop {
            let old = (low, high);
            let scan = low..high;
            for column in scan {
                let cell = &line[column];
                if cell.flags.contains(CellFlags::WIDE) {
                    high = high.max((column + 2).min(cols));
                } else if cell.flags.contains(CellFlags::WIDE_CONT) && column > 0 {
                    // When: `cell.flags` contains `WIDE_CONT` and `column > 0`, include its lead cell.
                    low = low.min(column - 1);
                }
            }
            if (low, high) == old {
                // When: `(low, high) == old`, the scan found the complete wide-cell span.
                return (low, high);
            }
        }
    }

    pub(super) fn repair_wide_row(&mut self, row: usize, fill: Cell) {
        let cols = self.cols as usize;
        let line = self.visible[row].edit_cells();
        for column in 0..cols {
            let flags = line[column].flags;
            if flags.contains(CellFlags::WIDE) {
                if column + 1 >= cols || !line[column + 1].flags.contains(CellFlags::WIDE_CONT) {
                    line[column] = fill.clone();
                }
            } else if flags.contains(CellFlags::WIDE_CONT)
                && (column == 0 || !line[column - 1].flags.contains(CellFlags::WIDE))
            {
                // When: `flags` has `WIDE_CONT` without a preceding `WIDE`, replace the orphan.
                line[column] = fill.clone();
            }
        }
    }

    #[inline]
    fn apply_rare_attrs(
        cell: &mut Cell,
        hyperlink: Option<HyperlinkId>,
        underline_style: UnderlineStyle,
        underline_color: Option<Color>,
    ) {
        cell.set_hyperlink(hyperlink);
        cell.set_underline_style(underline_style);
        cell.set_underline_color(underline_color);
    }

    fn wrap_linefeed_with(&mut self, region: Option<(u16, u16)>, fill: Cell) {
        if let Some((top, bottom)) = region {
            // When: `region` is `Some((top, bottom))`, apply its bottom margin.
            if self.cursor.row == bottom {
                // When: `self.cursor.row == bottom`, scroll the region before marking the new continuation row.
                self.scroll_region_up_with(top, bottom, 1, fill);
                self.set_soft_wrapped_from_previous(self.cursor.row, true);
                return;
            }
            if self.cursor.row + 1 >= self.rows {
                // When: the last row lies outside the region, no row follows it and nothing may
                // scroll. The text restarts on this same row, which therefore continues no other.
                self.clear_pending_wrap();
                self.mark_row(self.cursor.row);
                self.set_soft_wrapped_from_previous(self.cursor.row, false);
                self.bump();
                return;
            }
        }
        self.linefeed_with(fill);
        self.set_soft_wrapped_from_previous(self.cursor.row, true);
    }

    /// Move the cursor to column 0 of the current row.
    pub fn carriage_return(&mut self) {
        self.clear_pending_wrap();
        self.cursor.col = 0;
        let row = self.cursor.row;
        self.mark_row(row);
        self.bump();
    }

    /// Advance the cursor one row, scrolling the visible region if needed.
    pub fn linefeed(&mut self) {
        self.linefeed_with(Cell::default());
    }

    /// Advance the cursor one row, using `fill` for any row newly exposed by
    /// scrolling. This models terminals with background-color erase (BCE):
    /// when a colored app scrolls, the blank line inherits the active SGR
    /// rendition instead of reverting to the theme default.
    pub fn linefeed_with(&mut self, fill: Cell) {
        self.clear_pending_wrap();
        let old = self.cursor.row;
        // `scroll_up_with` already marks every row dirty when linefeed starts
        // at the bottom edge.
        if self.cursor.row + 1 >= self.rows {
            self.scroll_up_with(1, fill);
        } else {
            // When: `self.cursor.row + 1 < self.rows`, advance without scrolling.
            self.cursor.row += 1;
        }
        // Both leaving and arriving rows count as touched (cursor moved
        // through them, even if the cells themselves are unchanged — the
        // renderer may need to redraw the cursor on either).
        self.mark_row(old);
        self.mark_row(self.cursor.row);
        self.set_soft_wrapped_from_previous(self.cursor.row, false);
        self.bump();
    }

    /// Move the cursor one column to the left (does not erase).
    pub fn backspace(&mut self) {
        self.cursor.col = self.settle_cursor().col.saturating_sub(1);
        let row = self.cursor.row;
        self.mark_row(row);
        self.bump();
    }

    /// Move cursor to (row, col), clamping to grid bounds.
    pub fn goto(&mut self, row: u16, col: u16) {
        self.clear_pending_wrap();
        let old_row = self.cursor.row;
        self.cursor.row = row.min(self.rows.saturating_sub(1));
        self.cursor.col = col.min(self.cols.saturating_sub(1));
        // Both leaving and arriving rows need re-render so the cursor
        // quad doesn't lag behind.
        self.mark_row(old_row);
        self.mark_row(self.cursor.row);
        self.bump();
    }

    /// Move through an explicit hard-line control without scrolling the grid.
    pub fn goto_hard_line(&mut self, row: u16, col: u16) {
        self.goto(row, col);
        self.set_soft_wrapped_from_previous(self.cursor.row, false);
    }
}

#[cfg(test)]
#[path = "grid_write_tests.rs"]
mod grid_write_tests;
