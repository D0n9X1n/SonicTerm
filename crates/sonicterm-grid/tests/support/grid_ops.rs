//! Random terminal output and edits applied to two grids: one through the run writers and with rows
//! pinned by views, the other one character at a time with nothing pinned. Both must stay equal.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::{Cell, CellFlags, Color, Grid, GridView, HyperlinkId, UnderlineStyle};

const WIDTHS: [u16; 7] = [1, 2, 7, 40, 80, 125, 300];
const MOST_VIEWS: usize = 3;

/// Pieces a line is built from: ordinary text, wide and marked clusters, line drawing, a character
/// three columns wide, and controls that reach the grid as characters.
const PIECES: [&str; 14] = [
    "plain words and 0123456789 ",
    "x",
    "caf\u{e9} e\u{301}",
    "\u{4e2d}\u{6587}\u{ac00}",
    "\u{754c}\u{301}",
    "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
    "\u{1f680}\u{fe0f}",
    "\u{2500}\u{2502}\u{2588}\u{2591}",
    "a\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}\u{308}\u{309}\u{30a}\u{30b}\u{30c}\u{30d}",
    "\u{301}",
    "\u{17d8}",
    "tab\u{7f}\u{1}end",
    "\u{85}",
    "                    ",
];

/// Write `text` as the parser does: whole runs where a run writer takes them, else one character.
fn print_runs(grid: &mut Grid, text: &str, style: &Cell) {
    let mut offset = 0;
    while let Some(character) = text[offset..].chars().next() {
        let rest = &text[offset..];
        let (taken, last) = grid.put_text_run(rest, style.fg, style.bg, style.flags);
        assert_eq!(rest[..taken].chars().next_back(), last, "the run ends in its last character");
        if last.is_none() {
            // When: the run writer took nothing, the scalar writer must make progress.
            grid.put_char(character, style.fg, style.bg, style.flags);
        }
        offset += taken.max(usize::from(last.is_none()) * character.len_utf8());
    }
}

/// A view of the fast grid with a hash of what it showed when it was taken.
struct Pinned {
    view: GridView,
    shown: u64,
}

impl Pinned {
    fn new(view: GridView) -> Self {
        let shown = Self::hash_rows(&view);
        Self { view, shown }
    }

    fn hash_rows(view: &GridView) -> u64 {
        let mut hasher = DefaultHasher::new();
        for abs in (view.view_top_abs()..).map_while(|abs| view.row_at_abs(abs)) {
            abs.hash(&mut hasher);
        }
        hasher.finish()
    }
}

/// Both grids, the views held on the fast one, and the state of the random sequence.
pub(super) struct GridPair {
    pub(super) fast: Grid,
    pub(super) scalar: Grid,
    views: Vec<Pinned>,
    state: u64,
    /// The content sequence before the last step, the same in both grids.
    step_started_at: u64,
}

impl GridPair {
    pub(super) fn new(seed: u64) -> Self {
        let mut pair = Self {
            fast: Grid::new(80, 6),
            scalar: Grid::new(80, 6),
            views: Vec::new(),
            state: seed | 1,
            step_started_at: 0,
        };
        let limit = [0, 5, 60, 330][pair.pick(4)];
        pair.both(|grid| grid.set_scrollback_limit(limit));
        pair
    }

    fn pick(&mut self, bound: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state % bound as u64) as usize
    }

    fn both(&mut self, mut edit: impl FnMut(&mut Grid)) {
        edit(&mut self.fast);
        edit(&mut self.scalar);
    }

    /// A blank or erase cell: usually the default, else colored, linked or marked.
    fn fill(&mut self) -> Cell {
        let mut fill = Cell::default();
        match self.pick(8) {
            0 => fill.bg = Color::Indexed(4),
            1 => fill.set_hyperlink(Some(HyperlinkId(9))),
            2 => fill.set_extras(Some("\u{301}".repeat(20).into_boxed_str())),
            3 => fill.ch = '.',
            _ => {}
        }
        fill
    }

    /// The rendition of the next text: usually the default.
    fn style(&mut self) -> Cell {
        let mut style = Cell::default();
        match self.pick(6) {
            0 => style.fg = Color::Indexed(self.pick(8) as u8),
            1 => style.flags = CellFlags::BOLD | CellFlags::PROMPT_INPUT,
            _ => {}
        }
        style
    }

    /// Print a few pieces, sometimes as one ASCII run, sometimes with rare attributes.
    fn print(&mut self) {
        let style = self.style();
        match self.pick(8) {
            0 => {
                let (link, curly) = (self.pick(3) as u64 + 1, self.pick(2) == 0);
                let line = if curly { UnderlineStyle::Curly } else { UnderlineStyle::Single };
                let color = curly.then_some(Color::Rgb(1, 2, 3));
                self.both(|grid| {
                    for character in "link \u{4e2d}".chars() {
                        let id = Some(HyperlinkId(link));
                        grid.put_char_styled(
                            character,
                            style.fg,
                            style.bg,
                            style.flags,
                            id,
                            line,
                            color,
                        );
                    }
                });
            }
            1..=3 => {
                let start = self.pick(20) as u8;
                let bytes = [0u8; 60].map(|_| b'a' + start % 26);
                let bytes = &bytes[..self.pick(60) + 1];
                if !self.fast.try_put_ascii_run(bytes, style.fg, style.bg, style.flags) {
                    for &byte in bytes {
                        self.fast.put_char(char::from(byte), style.fg, style.bg, style.flags);
                    }
                }
                for &byte in bytes {
                    self.scalar.put_char(char::from(byte), style.fg, style.bg, style.flags);
                }
            }
            _ => {
                for _ in 0..=self.pick(4) {
                    let text = PIECES[self.pick(PIECES.len())];
                    print_runs(&mut self.fast, text, &style);
                    for character in text.chars() {
                        self.scalar.put_char(character, style.fg, style.bg, style.flags);
                    }
                }
            }
        }
    }

    /// Print many short lines, so history reaches its limit and rows evict each other.
    fn flood(&mut self) {
        for _ in 0..self.pick(40) {
            self.print();
            let fill = self.fill();
            self.both(|grid| {
                grid.carriage_return();
                grid.linefeed_with(fill.clone());
            });
        }
    }

    /// Apply one random operation to both grids; views are taken on the fast one alone.
    pub(super) fn step(&mut self) {
        let (cols, rows) = (usize::from(self.fast.cols), usize::from(self.fast.rows));
        let (row, col) = (self.pick(rows) as u16, self.pick(cols) as u16);
        let last = (usize::from(row) + self.pick(rows)).min(rows - 1) as u16;
        let (count, lines) = (self.pick(cols) + 1, self.pick(3) as u16 + 1);
        let fill = self.fill();
        self.step_started_at = self.fast.content_seq();
        match self.pick(40) {
            0..=11 => self.print(),
            12 | 13 => self.both(|grid| {
                grid.carriage_return();
                grid.linefeed_with(fill.clone());
            }),
            14 | 15 => self.both(|grid| grid.goto(row, col)),
            16 => self.both(Grid::tab),
            17 => self.both(Grid::backspace),
            18 => self.both(|grid| grid.erase_line_to_end_with(fill.clone())),
            19 => self.both(|grid| grid.erase_line_to_start_with(fill.clone())),
            20 => self.both(|grid| grid.erase_line_with(fill.clone())),
            21 => self.both(|grid| grid.erase_below_with(fill.clone())),
            22 => self.both(|grid| grid.erase_above_with(fill.clone())),
            23 => self.both(|grid| grid.erase_screen_with(fill.clone())),
            24 => self.both(|grid| grid.erase_cells_with(row, col, count, fill.clone())),
            25 => self.both(|grid| grid.insert_cells_with(row, col, count, fill.clone())),
            26 => self.both(|grid| grid.delete_cells_with(row, col, count, fill.clone())),
            27 => self.both(|grid| grid.scroll_up_with(lines, fill.clone())),
            28 => self.both(|grid| grid.scroll_down_with(lines, fill.clone())),
            29 => self.both(|grid| grid.scroll_region_up_with(row, last, lines, fill.clone())),
            30 => self.both(|grid| grid.scroll_region_down_with(row, last, lines, fill.clone())),
            31 => {
                let (width, height) = (WIDTHS[self.pick(WIDTHS.len())], self.pick(6) as u16 + 2);
                self.both(|grid| grid.resize(width, height));
            }
            32 => self.both(|grid| {
                if grid.is_alt() {
                    grid.leave_alt_screen();
                } else {
                    grid.enter_alt_screen();
                }
            }),
            33 => self.both(|grid| grid.set_autowrap(!grid.autowrap())),
            34 => self.both(|grid| {
                grid.compact_cold_history();
            }),
            35 => self.both(|grid| grid.row_mut(row)[usize::from(col)] = fill.clone()),
            36 => self.flood(),
            37 if self.pick(4) == 0 => self.both(Grid::clear_scrollback),
            _ => self.take_view(),
        }
    }

    /// Pin some rows of the fast grid, and let the oldest view go once there are a few.
    fn take_view(&mut self) {
        let top = match self.pick(3) {
            0 => Some(self.pick(self.fast.scrollback_len() + 1) as u64),
            _ => None,
        };
        let view = match self.pick(2) {
            0 => self.fast.freeze_view(top),
            _ => self.fast.freeze_display_view(top),
        };
        self.views.push(Pinned::new(view));
        if self.views.len() > MOST_VIEWS {
            self.release_view();
        }
    }

    /// Drop the oldest view after checking that no later edit reached the rows it shares.
    fn release_view(&mut self) {
        let oldest = self.views.remove(0);
        assert_eq!(Pinned::hash_rows(&oldest.view), oldest.shown, "an edit reached a pinned row");
    }

    /// Compare everything a reader can see. `whole` includes history, else only the live rows.
    pub(super) fn assert_equal(&self, whole: bool, context: &str) {
        let (fast, scalar) = (&self.fast, &self.scalar);
        assert_eq!((fast.cols, fast.rows), (scalar.cols, scalar.rows), "{context}");
        assert_eq!(fast.cursor, scalar.cursor, "{context}");
        assert_eq!(fast.pending_wrap(), scalar.pending_wrap(), "{context}");
        assert_eq!(fast.revision(), scalar.revision(), "{context}");
        assert_eq!(fast.content_seq(), scalar.content_seq(), "{context}");
        assert_eq!(fast.dirty_generation(), scalar.dirty_generation(), "{context}");
        assert!(fast.dirty_rows().eq(scalar.dirty_rows()), "{context}: dirty rows");
        assert_eq!(fast.scrollback_len(), scalar.scrollback_len(), "{context}");
        assert_eq!(fast.scrollback_evicted(), scalar.scrollback_evicted(), "{context}");
        assert_eq!(fast.lines_scrolled(), scalar.lines_scrolled(), "{context}");
        let live = fast.scrollback_len() as u64;
        let first = if whole { 0 } else { live };
        for abs in first..live + u64::from(fast.rows) {
            // Row equality covers the cells and the incoming wrap mark, whatever the storage form.
            assert_eq!(fast.row_at_abs(abs), scalar.row_at_abs(abs), "{context} row {abs}");
            // A mark after the last column stamps the row again, before or after the row below that
            // lost its wrap. No reader sees that order, only which rows the step changed.
            let changed = [fast, scalar]
                .map(|grid| grid.row_content_seq_at_abs(abs).unwrap() > self.step_started_at);
            assert_eq!(changed[0], changed[1], "{context} row {abs}: changed since the last step");
        }
    }

    /// Release every view, so that nothing outside the grids holds a row.
    pub(super) fn release_views(&mut self) {
        while !self.views.is_empty() {
            self.release_view();
        }
        self.views = Vec::new();
    }

    /// Bytes of the list of views itself, which no grid accounts for.
    #[allow(dead_code, reason = "only the allocator check adds up what is outside the grids")]
    pub(super) fn list_bytes(&self) -> usize {
        self.views.capacity() * size_of::<Pinned>()
    }
}
