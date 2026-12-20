//! Identical geometry, strings and styled writes across grid and parser heap checks.

use sonicterm_grid::grid::{CellFlags, Color, Grid};
use sonicterm_grid::hyperlink::HyperlinkId;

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

pub(super) fn write_row(grid: &mut Grid, row: u16, text: &str) {
    grid.goto(row, 0);
    let link = text.find("https://");
    for (offset, character) in text.char_indices() {
        let target = link.filter(|&start| offset >= start).map(|_| HyperlinkId(7));
        let color = if text.starts_with("   Compiling") && offset < 12 {
            Color::Rgb(20, 150, 75)
        } else {
            Color::Default
        };
        grid.put_char_linked(character, color, Color::Default, CellFlags::empty(), target);
    }
    assert_eq!(grid.cursor.row, row);
    assert!(grid.cursor.col < COLUMNS);
}
