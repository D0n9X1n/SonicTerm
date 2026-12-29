//! Output that arrives faster than it can be seen.
//!
//! A program that prints a lot sends many screens of text in one piece. All but the last screen would be written
//! to rows that scroll away before anything can read them. Rows that leave for good are therefore not written at
//! all, and rows that history keeps are stored there at once.

use super::*;
use crate::line::{character_columns, starts_with_mark, LineStorage, MarkedText};

/// The byte that opens an application string where a character could start.
const STRING_START: u8 = 0x9f;

/// How much text is looked at before a branch. It is less than a `u8` can count.
const BLOCK_BYTES: usize = 64;

/// The length of the start of `bytes` that is text, tabs and line ends. Text beyond ASCII is not checked here.
#[must_use]
pub fn flowing_text_len(bytes: &[u8]) -> usize {
    let stops = |byte: u8| {
        let line_byte = (byte == b'\t') | (byte == b'\n') | (byte == b'\r');
        ((byte < b' ') & !line_byte) | (byte == 0x7f)
    };
    let mut length = 0;
    // Whole blocks are checked without a branch per byte, which the compiler can vectorize.
    for block in bytes.as_chunks::<BLOCK_BYTES>().0 {
        if block.iter().fold(0, |any, byte| any | u8::from(stops(*byte))) != 0 {
            // When: `block` holds a byte that is no such text, the scan below finds which one.
            break;
        }
        length += block.len();
    }
    let rest = &bytes[length..];
    length + rest.iter().position(|byte| stops(*byte)).unwrap_or(rest.len())
}

/// The length of the start of `text` in which every line feed is one: a byte 0x9f outside a character would
/// swallow those behind it.
#[must_use]
pub fn length_before_string(text: &[u8]) -> usize {
    // Most such bytes follow the lead of a character, or one byte that goes on after the lead of a longer one,
    // which is seen in whole blocks at a time. Any other is looked at alone.
    let unclear = |before: u8, last: u8, byte: u8| {
        let second = (0xc2..0xf4).contains(&last) & (last != 0xe0);
        let third = (last & 0xc0 == 0x80) & (0xe1..0xf0).contains(&before) & (before != 0xed);
        (byte == STRING_START) & !(second | third)
    };
    let mut starts = (0..text.len()).step_by(BLOCK_BYTES).filter_map(|block_start| {
        let block = block_start..text.len().min(block_start + BLOCK_BYTES);
        // Most text holds no such byte at all, which a look at each byte alone tells soonest.
        if !text[block.clone()].iter().fold(false, |any, byte| any | (*byte == STRING_START)) {
            // When: `block` holds no STRING_START, nothing in it can open a string.
            return None;
        }
        let near = &text[block_start.saturating_sub(2)..block.end];
        let triples = near.iter().zip(near.iter().skip(1)).zip(near.iter().skip(2));
        // The first two bytes of the text have nothing before them.
        let found = triples.fold(block_start == 0, |any, ((before, last), byte)| {
            any | unclear(*before, *last, *byte)
        });
        block
            .filter(|_| found)
            .find(|index| text[*index] == STRING_START && !inside_character(text, *index))
    });
    starts.next().unwrap_or(text.len())
}

/// Whether the byte at `index` belongs to a whole character that starts before it.
fn inside_character(bytes: &[u8], index: usize) -> bool {
    let continues = |byte: &&u8| (0x80..0xc0).contains(*byte);
    let before = &bytes[..index];
    let start = index - before.iter().rev().take(3).take_while(continues).count();
    let first = std::str::from_utf8(&bytes[start.saturating_sub(1)..bytes.len().min(start + 3)]);
    let whole = first.map_or_else(|error| error.valid_up_to(), str::len);
    start > 0 && start - 1 + whole > index
}

/// The offset in `text` behind the newest line feed that `line_count` others follow.
#[must_use]
pub fn start_of_last_lines(text: &[u8], line_count: usize) -> Option<usize> {
    let is_feed = |byte: &u8| *byte == b'\n';
    let mut following = line_count;
    let mut end = text.len();
    // Whole blocks are counted without a branch per byte, which the compiler can vectorize.
    for block in text.rchunks(BLOCK_BYTES) {
        let feeds = usize::from(block.iter().fold(0, |sum, byte| sum + u8::from(is_feed(byte))));
        if feeds > following {
            // When: `feeds` is more than are still to follow, the one looked for is in this block.
            let mut before = block.iter().rev().enumerate().filter(|(_, byte)| is_feed(byte));
            return before.nth(following).map(|(distance, _)| end - distance);
        }
        following -= feeds;
        end -= block.len();
    }
    None
}

/// Where text that is not written would have left the cursor.
struct Flow {
    columns: usize,
    /// The next free column; `columns` while the next character has to wrap first.
    column: usize,
    /// Rows that text pushed off the top.
    scrolled: u64,
}

impl Flow {
    fn ascii(&mut self, length: usize) {
        let filled = self.column + length;
        if filled > self.columns {
            let wraps = (filled - 1) / self.columns;
            self.scrolled += wraps as u64;
            self.column = filled - wraps * self.columns;
        } else {
            // When: `filled` fits, the row takes the whole run.
            self.column = filled;
        }
    }

    /// Take `text`, or return false at a character whose place only the writer knows.
    fn unicode(&mut self, text: &str) -> bool {
        for character in text.chars() {
            // Most text beyond ASCII is Han, and this test is all its width takes.
            let width = match character {
                '\u{4e00}'..='\u{9fff}' => 2,
                _ => character_columns(character),
            };
            if width > 2 {
                // When: `width` is that of a control or of a rare wider character, the writer decides.
                return false;
            }
            if self.column + width > self.columns {
                // The character does not fit, so the row wraps, even with one column left.
                self.scrolled += 1;
                self.column = 0;
            }
            self.column += width;
        }
        true
    }
}

impl Grid {
    /// Whether rows that leave the region from `top` to `bottom` at its top are kept in history.
    #[must_use]
    pub fn region_feeds_history(&self, top: u16, bottom: u16) -> bool {
        top == 0 && bottom + 1 == self.rows && self.scrollback_limit > 0
    }

    /// Skip the start of `text`, which comes next with the cursor on the bottom row of a region whose rows leave
    /// for good, as far as the rest of `text` scrolls it away again. Go on as if it had been printed, and return
    /// its length. `valid_text` returns the start of its input that is whole characters without a control.
    pub fn skip_unseen_text(
        &mut self,
        top: u16,
        bottom: u16,
        text: &[u8],
        valid_text: impl Fn(&[u8]) -> &str,
    ) -> usize {
        let columns = usize::from(self.cols);
        let height = u64::from(bottom.saturating_sub(top)) + 1;
        let feeds = text.iter().filter(|byte| **byte == b'\n').count();
        let most_rows = feeds + text.len() / columns.max(1);
        if !self.autowrap || self.insert_mode || columns < 2 || most_rows as u64 <= height {
            // When: autowrap is off or insert_mode moves text, this count of rows is wrong; without most_rows it is
            // too small.
            return 0;
        }
        let mut flow = Flow { columns, column: usize::from(self.cursor.col), scrolled: 0 };
        let mut offset = 0;
        // The starts of the newest lines, as far as they may still be seen, and the one before them.
        let mut starts = VecDeque::new();
        while let Some(&byte) = text.get(offset) {
            let rest = &text[offset..];
            offset += match byte {
                b' '..=b'~' => {
                    let length = printable_ascii_len(rest);
                    flow.ascii(length);
                    length
                }
                b'\r' => {
                    flow.column = 0;
                    1
                }
                b'\n' => {
                    flow.scrolled += 1;
                    flow.column = flow.column.min(columns - 1);
                    starts.push_back((offset + 1, flow.column, flow.scrolled));
                    while starts.get(1).is_some_and(|start| start.2 + height <= flow.scrolled) {
                        starts.pop_front();
                    }
                    1
                }
                b'\t' => {
                    flow.column = usize::from(self.tab_target(flow.column as u16));
                    1
                }
                _ => {
                    // When: byte is no ASCII, whole characters are taken; anything else is the parser's.
                    let characters = valid_text(rest);
                    if characters.is_empty() || !flow.unicode(characters) {
                        // When: characters is empty or one of them has no known place, the count ends here.
                        break;
                    }
                    characters.len()
                }
            };
        }
        let unseen = starts.front().filter(|start| start.2 + height <= flow.scrolled);
        let Some(&(length, column, scrolled)) = unseen else {
            // When: `unseen` is None, some of every line stays on the screen.
            return 0;
        };
        if top == 0 && bottom + 1 == self.rows {
            // A whole screen without history counts what left it, and moves what names one of its rows.
            self.lines_scrolled = self.lines_scrolled.saturating_add(scrolled);
            self.rebase_prompts_after_drain(scrolled);
            self.rebase_semantic(scrolled);
        }
        self.goto(self.cursor.row, column as u16);
        length
    }

    /// Whether [`Self::store_unseen_lines`] can take the first line of `text`, so far as its characters tell.
    pub fn stores_first_line(&mut self, text: &[u8], valid_text: impl Fn(&[u8]) -> &str) -> bool {
        if matches!(text.get(printable_ascii_len(text)), Some(b'\r' | b'\t')) {
            // When: matches! finds a line end or a tab behind the ASCII, the rest of the line is not looked at.
            return true;
        }
        if let Some(marked) = self.marked_line(text, printable_ascii_len(text), &valid_text) {
            // When: marked_line finds a mark behind the ASCII, its letters decide.
            return marked.is_some();
        }
        let line = Line::text_of(valid_text(text), usize::from(self.cols), &mut self.row_buffers);
        line.map(|line| line.discard_text(&mut self.row_buffers)).is_some()
    }

    /// The line at the start of `text` when a combining mark follows its first `ascii_len` bytes, which are
    /// ASCII: `Some(None)` when only the writer can store it. `None` when no mark follows.
    fn marked_line(
        &self,
        text: &[u8],
        ascii_len: usize,
        valid_text: impl Fn(&[u8]) -> &str,
    ) -> Option<Option<MarkedText>> {
        (ascii_len > 0 && starts_with_mark(&text[ascii_len..])).then(|| {
            // An empty valid_text says that only the writer knows which characters share a cell.
            let joins = !valid_text(&text[ascii_len..]).is_empty();
            joins.then(|| MarkedText::read(text, usize::from(self.cols))).flatten()
        })
    }

    /// Store the lines at the start of `text` in history, as if each had been printed in the default style on the
    /// bottom row. The caller makes sure that a screen of further lines follows `text`, which are then printed
    /// from the top row. `valid_text` is that of [`Self::skip_unseen_text`]. Returns the length taken: whole
    /// lines up to one that only the writer can print, or zero with nothing changed.
    pub fn store_unseen_lines(&mut self, text: &[u8], valid_text: impl Fn(&[u8]) -> &str) -> usize {
        let columns = usize::from(self.cols);
        let ready = self.cursor.col == 0 && self.row(self.cursor.row).is_blank_text();
        if self.rows < 2 || !ready || !self.autowrap || self.insert_mode {
            // When: the row is not `ready` for a new line, or autowrap or insert_mode moves text, the writer does it.
            return 0;
        }
        let mut offset = 0;
        let mut stored = 0;
        let mut evicted = 0;
        let mut stamp = 0;
        let mut expanded = std::mem::take(&mut self.row_buffers.expanded);
        while offset < text.len() {
            let rest = &text[offset..];
            let mut length = printable_ascii_len(rest);
            let mut line = &rest[..length];
            let mut other = None;
            let mut marked = None;
            match rest.get(length) {
                Some(b'\r') => {
                    // When: get finds a line end, the line is ASCII and complete.
                }
                Some(b'\t') => {
                    // When: get finds a tab behind length, the columns it skips are blanks.
                    let Some(taken) = self.expand_tabs(rest, &mut expanded) else {
                        // When: expand_tabs returns None, the line wraps, and the writer prints it.
                        break;
                    };
                    length = taken;
                    line = &expanded;
                }
                _ if let Some(read) = self.marked_line(rest, length, &valid_text) => {
                    // When: marked_line finds a mark behind length, letters and marks are named by their codes.
                    let Some(read) = read else {
                        // When: `read` is None, some letter has no code yet, and writing it is what earns one.
                        break;
                    };
                    length = read.bytes;
                    marked = Some(read);
                }
                _ => {
                    // When: get finds another byte, the row takes palette cells for its characters.
                    let characters = valid_text(rest);
                    other = Line::text_of(characters, columns, &mut self.row_buffers);
                    if other.is_none() {
                        // When: `other` is None, the line needs more than one row of text, or cells.
                        break;
                    }
                    length = characters.len();
                }
            }
            // A pseudoterminal that runs out of room in a line end sends its carriage return twice.
            let returns = rest[length..].iter().take_while(|byte| **byte == b'\r').count();
            if returns == 0 || rest.get(length + returns) != Some(&b'\n') {
                // When: `returns` is zero or get finds no line feed, the writer prints the line.
                break;
            }
            if stored == 0 {
                // The rows on the screen are older than this line. The last of them is the blank one.
                for _ in 1..self.rows {
                    self.scroll_up_with(1, Cell::default());
                }
                stamp = self.content_seq;
            }
            if let Some(marked) = marked {
                evicted += self.store_marked_line(marked, stamp);
                stored += 1;
                self.check_history_budget(1);
            } else if let Some(other) = other {
                // When: `other` is there, the line has characters outside ASCII.
                evicted += self.store_text_line(other, stamp);
                stored += 1;
                self.check_history_budget(1);
            } else {
                // When: `marked` and `other` are None, the line is ASCII, and each row it wraps over takes its share.
                let row_count = line.len().div_ceil(columns).max(1);
                for number in 0..row_count {
                    let row = &line[number * columns..line.len().min((number + 1) * columns)];
                    evicted += self.store_text_row(row, stamp, number > 0);
                    self.check_history_budget(1);
                }
                stored += row_count;
            }
            offset += length + returns + 1;
        }
        self.row_buffers.expanded = expanded;
        if stored > 0 {
            self.note_evicted(evicted);
            self.lines_scrolled = self.lines_scrolled.saturating_add(stored as u64);
            self.goto(0, 0);
        }
        offset
    }

    /// Write the line at the start of `text` to `expanded` with blanks for its tabs, and return its length in
    /// `text`. `None` when it does not fit on one row.
    fn expand_tabs(&self, text: &[u8], expanded: &mut Vec<u8>) -> Option<usize> {
        let columns = usize::from(self.cols);
        expanded.clear();
        let mut offset = 0;
        loop {
            let length = printable_ascii_len(&text[offset..]);
            if expanded.len() + length > columns {
                // When: `length` more would pass `columns`, the line wraps.
                return None;
            }
            expanded.extend_from_slice(&text[offset..offset + length]);
            offset += length;
            if text.get(offset) != Some(&b'\t') {
                // When: get finds no tab at offset, the line is whole.
                return Some(offset);
            }
            if expanded.len() == columns {
                // When: `expanded` fills all columns, a tab goes back to the last one.
                return None;
            }
            expanded.resize(usize::from(self.tab_target(expanded.len() as u16)), b' ');
            offset += 1;
        }
    }

    /// Append one row of plain text to history, in the buffers of the row it pushes out. Returns how many rows
    /// that were, which the caller has to count as evicted.
    fn store_text_row(&mut self, text: &[u8], stamp: u64, wrapped: bool) -> u64 {
        let columns = usize::from(self.cols);
        let full = self.scrollback.len() >= self.scrollback_limit;
        if full && self.scrollback.turn_oldest_text(text, stamp, wrapped, columns) {
            // When: turn_oldest_text holds, the oldest row was plain text too and became the newest one.
            return 1;
        }
        let mut spare = self.take_oldest_buffers();
        let (mut line, allocated) = Line::history_text(text, columns, &mut spare);
        self.row_storage_allocs += u64::from(allocated);
        line.set_content_seq(stamp);
        line.set_soft_wrapped_from_previous(wrapped);
        self.scrollback.push_back(RowSlot::Owned(line));
        u64::from(full)
    }

    /// [`Self::store_text_row`] for a `line` that [`Line::text_of`] made.
    fn store_text_line(&mut self, mut line: Line, stamp: u64) -> u64 {
        let full = self.scrollback.len() >= self.scrollback_limit;
        let mut spare = self.take_oldest_buffers();
        let allocated = line.pack_text_for_history(&mut spare, &mut self.row_buffers);
        self.row_storage_allocs += u64::from(allocated == Some(true));
        line.set_content_seq(stamp);
        self.scrollback.push_back(RowSlot::Owned(line));
        u64::from(full)
    }

    /// [`Self::store_text_row`] for a line whose letters have marks.
    fn store_marked_line(&mut self, marked: MarkedText, stamp: u64) -> u64 {
        let full = self.scrollback.len() >= self.scrollback_limit;
        let mut spare = self.take_oldest_buffers();
        let (mut line, allocated) = marked.into_line(&mut spare);
        self.row_storage_allocs += u64::from(allocated);
        line.set_content_seq(stamp);
        self.scrollback.push_back(RowSlot::Owned(line));
        u64::from(full)
    }

    /// Take the oldest row out of a full history and return its buffers, unless a view still reads it.
    fn take_oldest_buffers(&mut self) -> Option<LineStorage> {
        if self.scrollback.len() < self.scrollback_limit {
            // When: history has fewer rows than scrollback_limit, none has to go.
            return None;
        }
        let mut oldest = self.scrollback.pop_front()?;
        oldest.unique().map(|line| line.take_emptied(&mut self.row_buffers))
    }
}

#[cfg(test)]
#[path = "grid_flood_tests.rs"]
mod grid_flood_tests;
