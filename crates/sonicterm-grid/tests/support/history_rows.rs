//! Identical geometry, strings and styled writes across grid and parser heap checks.

use sonicterm_grid::grid::{Cell, CellFlags, Color, Grid};
use sonicterm_grid::hyperlink::HyperlinkId;
use sonicterm_grid::line::LineStorage;

pub(super) const COLUMNS: u16 = 120;
pub(super) const ROWS: u16 = 24;
pub(super) const DEPTH: usize = 24 * 192;

// Fixed Cargo package/version pairs, workspace shell commands and localized editor lines.
// No shell, locale, host checkout path, terminal escape parsing or clock enters the corpus.
pub(super) const BUILD: &[&str] = &[
    "   Compiling anyhow v1.0.105",
    "   Compiling unicode-width v0.2.3",
    "   Compiling bitflags v2.13.2",
    "   Compiling serde v1.0.230",
    "   Compiling wgpu v30.0.2",
    "[workspace-gate] pinned desktop winit unit and integration tests",
    "[workspace-gate] cargo test --workspace --lib --bins --tests --no-fail-fast",
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
];
pub(super) const SHELL: &[&str] = &[
    "$ ls crates/sonicterm-grid/src/grid*.rs",
    "crates/sonicterm-grid/src/grid.rs",
    "crates/sonicterm-grid/src/grid_dirty.rs",
    "crates/sonicterm-grid/src/grid_history.rs",
    "$ git status --short",
    " M crates/sonicterm-grid/tests/grid_heap_truth.rs",
    "$ cargo test --locked -p sonicterm-grid",
    "$ printf '%s\\n' https://example.org/docs",
];
pub(super) const EDITOR: &[&str] = &[
    "        (\"zh-CN\", \"新建标签页\", \"向左调整窗格 37 步\"),",
    "        (\"ja\", \"新しいタブ\", \"ペインを左に 37 ステップ調整\"),",
    "            \"現在の設定を保存しました\",",
    "    palette.set_query(\"新しいタブ\");",
    "    let title = \"cafe\u{0301} / 編集 / 构建 / \u{1f680}\";",
    "    assert_eq!(grid.row(0)[0].ch, '界');",
    "    let query = \"e\u{0301}cole\";",
    "    let path = \"https://例え.example/パス\";",
];

/// The color [`write_row`] gives the start of a build line.
pub(super) const BUILD_COLOR: Color = Color::Rgb(20, 150, 75);

/// Send rows in `style`'s colors and flags, which are not in the palette table, to history until every row
/// shares one set of cells for them. No grid is charged for those cells, so a test makes them before it measures.
pub(super) fn share_style(style: &Cell) {
    let mut grid = Grid::new(COLUMNS, 1);
    for _ in 0..DEPTH {
        // Changing letters keep the row from being stored as a few long runs.
        for (column, cell) in grid.row_mut(0).as_flat_slice_mut()[..40].iter_mut().enumerate() {
            *cell = style.clone();
            cell.ch = char::from(b'a' + (column % 26) as u8);
        }
        grid.scroll_up(1);
        let stored = grid.scrollback_iter().last().expect("the row that left");
        if matches!(stored.storage(), LineStorage::Colored(_)) {
            return;
        }
    }
    panic!("a style that comes back gets shared cells");
}

/// Send `lines` to history until the marked letters in them share cells, for the same reason.
pub(super) fn share_letters(lines: &[&str]) {
    let mut grid = Grid::new(COLUMNS, 1);
    for line in (0..8).flat_map(|_| lines) {
        write_row(&mut grid, 0, line);
        grid.scroll_up(1);
    }
}

pub(super) fn write_row(grid: &mut Grid, row: u16, text: &str) {
    grid.goto(row, 0);
    let link = text.find("https://");
    for (offset, character) in text.char_indices() {
        let target = link.filter(|&start| offset >= start).map(|_| HyperlinkId(7));
        let color = if text.starts_with("   Compiling") && offset < 12 {
            BUILD_COLOR
        } else {
            Color::Default
        };
        grid.put_char_linked(character, color, Color::Default, CellFlags::empty(), target);
    }
    assert_eq!(grid.cursor.row, row);
    assert!(grid.cursor.col < COLUMNS);
}
