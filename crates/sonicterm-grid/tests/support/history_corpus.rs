//! Deterministic screen cells from package builds, shell output and multilingual editing.

use super::{check_view_heap, CellFlags, Color, CountCell, Grid, HyperlinkId, LOCAL_BYTES};

/// Fill a grid with text carrying grapheme extras, the way accented or ZWJ
/// emoji output does.
///
/// Each lead character is followed by `marks` zero-width combining marks. Those
/// do not advance the cursor; they are appended to the lead cell's extras
/// string, one heap allocation per cell that the cell's own size does not
/// describe.
pub(super) fn fill_with_extras(cols: u16, rows: u32, marks: usize) -> Grid {
    let mut grid = Grid::new(cols, 24);
    grid.set_scrollback_limit(usize::MAX);
    for _ in 0..rows {
        for _ in 0..cols {
            grid.put_char('a', Color::Default, Color::Default, CellFlags::empty());
            for _ in 0..marks {
                // U+0301 COMBINING ACUTE ACCENT: zero width, 2 bytes UTF-8.
                grid.put_char('\u{0301}', Color::Default, Color::Default, CellFlags::empty());
            }
        }
        grid.put_char('\n', Color::Default, Color::Default, CellFlags::empty());
    }
    grid
}

const COLUMNS: u16 = 120;
const ROWS: u16 = 24;
const DEPTH: usize = 24 * 192;

// Fixed Cargo package/version pairs, workspace shell commands and localized editor lines.
// No shell, locale, host checkout path, terminal escape parsing or clock enters the corpus.
const BUILD: &[&str] = &[
    "   Compiling anyhow v1.0.105",
    "   Compiling unicode-width v0.2.3",
    "   Compiling bitflags v2.13.2",
    "   Compiling serde v1.0.230",
    "   Compiling wgpu v30.0.2",
    "[workspace-gate] pinned desktop winit unit and integration tests",
    "[workspace-gate] cargo test --workspace --lib --bins --tests --no-fail-fast",
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
];
const SHELL: &[&str] = &[
    "$ ls crates/sonicterm-grid/src/grid*.rs",
    "crates/sonicterm-grid/src/grid.rs",
    "crates/sonicterm-grid/src/grid_dirty.rs",
    "crates/sonicterm-grid/src/grid_history.rs",
    "$ git status --short",
    " M crates/sonicterm-grid/tests/grid_heap_truth.rs",
    "$ cargo test --locked -p sonicterm-grid",
    "$ printf '%s\\n' https://example.org/docs",
];
const EDITOR: &[&str] = &[
    "        (\"zh-CN\", \"新建标签页\", \"向左调整窗格 37 步\"),",
    "        (\"ja\", \"新しいタブ\", \"ペインを左に 37 ステップ調整\"),",
    "            \"現在の設定を保存しました\",",
    "    palette.set_query(\"新しいタブ\");",
    "    let title = \"cafe\u{0301} / 編集 / 构建 / \u{1f680}\";",
    "    assert_eq!(grid.row(0)[0].ch, '界');",
    "    let query = \"e\u{0301}cole\";",
    "    let path = \"https://例え.example/パス\";",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Flat,
    Prefix,
    Production,
}

thread_local! {
    static PEAK: CountCell<isize> = const { CountCell::new(0) };
}

/// Called after the allocator records the new net balance for alloc or realloc. A
/// shrink cannot raise the peak. Neither TLS accessor allocates or runs destructors.
pub(super) fn note_peak() {
    let _ = LOCAL_BYTES.try_with(|bytes| {
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(bytes.get())));
    });
}

fn live() -> isize {
    LOCAL_BYTES.with(CountCell::get)
}

/// A released scratch buffer distinguishes a high-water measurement from a final balance.
pub(super) fn check_peak() {
    let before = live();
    PEAK.set(before);
    let mut scratch = vec![1u8; 4096];
    scratch.reserve_exact(4096);
    std::hint::black_box(&scratch);
    let reserved = scratch.capacity();
    drop(scratch);
    assert_eq!(live(), before);
    assert_eq!(PEAK.get() - before, reserved as isize);
}

fn write_row(grid: &mut Grid, row: u16, text: &str) {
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

/// A pin suppresses ordinary ejection compaction. Promote each page exactly once on
/// every path so the controls pay the same Arc headers and history spine as production.
fn measure(lines: &[&str], form: Form) -> (Grid, usize, usize) {
    let before = live();
    PEAK.set(before);
    let mut grid = Grid::new(COLUMNS, ROWS);
    grid.set_scrollback_limit(DEPTH);
    for start in (0..DEPTH).step_by(usize::from(ROWS)) {
        for row in 0..ROWS {
            write_row(&mut grid, row, lines[(start + usize::from(row)) % lines.len()]);
            // Take the same mutable borrow in every arm so all content stamps match.
            let line = grid.row_mut(row);
            if form == Form::Prefix {
                drop(line.compress_releasing().or_else(|| line.try_trim()));
            }
        }
        let pin = (form != Form::Production).then(|| grid.freeze_view(None));
        grid.scroll_up(ROWS);
        drop(pin);
        if form == Form::Production {
            drop(grid.freeze_view(Some(start as u64)));
        }
    }
    let retained = usize::try_from(live() - before).unwrap();
    let peak = usize::try_from(PEAK.get() - before).unwrap();
    assert_eq!(grid.scrollback_len(), DEPTH);
    assert_eq!((grid.scrollback_evicted(), grid.budget_trimmed_rows()), (0, 0));
    check_view_heap(&grid, before);
    assert!(peak >= retained, "{form:?}: peak {peak} below retained {retained}");
    (grid, retained, peak)
}

/// Report both comparisons. A flat baseline alone does not establish an incremental
/// improvement over the existing uniform and prefix encodings.
pub(super) fn compare() {
    let mixed = [BUILD, SHELL, EDITOR].concat();
    for (label, lines) in
        [("build", BUILD), ("shell", SHELL), ("editor", EDITOR), ("mixed", mixed.as_slice())]
    {
        let before = live();
        let (flat, flat_bytes, flat_peak) = measure(lines, Form::Flat);
        let (prefix, prefix_bytes, prefix_peak) = measure(lines, Form::Prefix);
        let (current, current_bytes, current_peak) = measure(lines, Form::Production);
        assert!(flat.scrollback_iter().all(|row| row.storage().is_flat()));
        assert!(prefix.scrollback_trimmed_rows() > 0 && current.scrollback_trimmed_rows() > 0);
        let reads = super::alloc_events();
        for (index, row) in flat.scrollback_iter().enumerate() {
            assert_eq!(Some(row), prefix.scrollback_row(index));
            assert_eq!(Some(row), current.scrollback_row(index));
            let stamp = flat.row_content_seq_at_abs(index as u64);
            assert_eq!(prefix.row_content_seq_at_abs(index as u64), stamp);
            assert_eq!(current.row_content_seq_at_abs(index as u64), stamp);
        }
        assert_eq!(super::alloc_events(), reads, "borrowed reads must not materialize history");
        assert!(flat.rows_iter().eq(current.rows_iter()));
        assert!(flat.rows_iter().eq(prefix.rows_iter()));
        drop((current, prefix, flat));
        assert_eq!(live(), before, "{label}: residual allocation");
        let target = |control: usize| current_bytes * 5 <= control * 4;
        eprintln!(
            "history_corpus {label} rows={DEPTH} cols={COLUMNS} retained/peak \
             flat={flat_bytes}/{flat_peak} prefix={prefix_bytes}/{prefix_peak} \
             production={current_bytes}/{current_peak} saved_20pct_flat={} saved_20pct_prefix={}",
            target(flat_bytes),
            target(prefix_bytes)
        );
    }
}
