use super::*;
use sonicterm_grid::grid::{CellFlags, Color};

/// A context for pane 1's cell (0, 0) on a live view with every setting at its default.
fn context() -> DetectionContext {
    DetectionContext {
        pane_id: 1,
        pointed: (0, 0),
        view_top: 0,
        rows_below: false,
        scrollback_evicted: 0,
        screen_epoch: 0,
        size_generation: 0,
        alt_screen: false,
        cwd_revision: 0,
        clickable_local_targets: true,
        clickable_bare_names: false,
        clickable_path_max_chars: 1024,
    }
}

fn no_link_lookup(_: HyperlinkId) -> bool {
    panic!("a plain-text cache hit must not consult the registry");
}

/// Matching stamps and registry answers are not evidence that two grids are the same.
/// Exercise exhaustion through the private comparison because grids issue their own IDs.
#[test]
fn only_the_same_nonzero_grid_can_reuse_plain_or_linked_results() {
    let original = Grid::new(10, 4);
    let other = Grid::new(10, 4);
    assert_ne!(original.identity(), other.identity());
    assert_eq!(original.row_content_seq_at_abs(0), other.row_content_seq_at_abs(0));
    for linked in [false, true] {
        let frame = FrameRows::new(&original, 0);
        assert!(frame.row(0).is_some());
        if linked {
            frame.note_link(HyperlinkId(7), true);
        }
        let mut cache = HoverDetectionCache::default();
        cache.store(context(), &frame, None);
        assert_eq!(cache.lookup(&context(), &original, |_| true), Some(None));
        assert!(cache.lookup(&context(), &other, |_| true).is_none());
        assert!(cache.entry_for_grid(0).is_none());
        cache.entry.as_mut().unwrap().grid_identity = 0;
        assert!(cache.entry_for_grid(0).is_none());
        assert!(cache.lookup(&context(), &original, |_| true).is_none());
    }
}

/// Facts from either side of RIS can be read in any order. Even a cached no-target result
/// must be rechecked against the supplied projection, not the latest live registry.
#[test]
fn frozen_link_presence_guards_both_directions_across_reset() {
    let mut parser = sonicterm_vt::vt::Parser::new(Grid::new(40, 4));
    parser.advance(b"\x1b]8;;https://shown.example/\x07label\x1b]8;;\x07\r\n\r\n\r\n\r\n");
    let before = parser.grid_mut().freeze_view(Some(0));
    let shown = parser.display_facts(&before);
    let link = before.row_at_abs(0).unwrap()[0].hyperlink().unwrap();
    parser.advance(b"\x1bc");
    let after = parser.grid_mut().freeze_view(Some(0));
    let cleared = parser.display_facts(&after);
    assert_eq!(before.row_content_seq_at_abs(0), after.row_content_seq_at_abs(0));
    assert!(shown.hyperlink(link).is_some() && cleared.hyperlink(link).is_none());
    let grid = parser.grid();
    for (first, second) in [(&shown, &cleared), (&cleared, &shown)] {
        let frame = FrameRows::new(grid, 0);
        assert!(frame.row(0).is_some());
        frame.note_link(link, first.hyperlink(link).is_some());
        let mut cache = HoverDetectionCache::default();
        cache.store(context(), &frame, None);
        let lookup = |facts: &sonicterm_vt::vt::TerminalFacts| {
            cache.lookup(&context(), grid, |id| {
                assert_eq!(id, link);
                facts.hyperlink(id).is_some()
            })
        };
        assert_eq!(lookup(first), Some(None));
        assert_eq!(lookup(second), None);
        assert_eq!(lookup(first), Some(None));
    }
}

/// Write `text` at the cursor.
fn write(grid: &mut Grid, text: &str) {
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
    }
}

/// A stored result is reused for the same context while its read rows keep their stamps; a
/// write to a row outside the span keeps it, and a write inside the span drops it.
#[test]
fn a_result_is_reused_until_a_row_in_its_read_span_changes() {
    let mut grid = Grid::new(10, 4);
    let mut cache = HoverDetectionCache::default();
    assert!(
        cache.lookup(&context(), &grid, no_link_lookup).is_none(),
        "an empty cache answers nothing"
    );
    let frame = FrameRows::new(&grid, 0);
    assert!(frame.row(0).is_some() && frame.row(1).is_some());
    cache.store(context(), &frame, None);
    assert_eq!(
        cache.lookup(&context(), &grid, no_link_lookup),
        Some(None),
        "a cached no-target is a hit"
    );
    grid.cursor.row = 3;
    write(&mut grid, "x");
    assert_eq!(
        cache.lookup(&context(), &grid, no_link_lookup),
        Some(None),
        "row 3 is outside the span"
    );
    grid.cursor.row = 1;
    write(&mut grid, "y");
    assert!(cache.lookup(&context(), &grid, no_link_lookup).is_none(), "row 1 is inside the span");
}

/// Any change to the context misses, one field at a time, and `clear` forgets the result.
#[test]
fn any_context_change_misses_and_clear_forgets() {
    let grid = Grid::new(10, 4);
    let mut cache = HoverDetectionCache::default();
    cache.store(context(), &FrameRows::new(&grid, 0), None);
    let changes: [fn(&mut DetectionContext); 12] = [
        |changed| changed.pane_id = 2,
        |changed| changed.pointed = (0, 1),
        |changed| changed.view_top = 1,
        |changed| changed.rows_below = true,
        |changed| changed.scrollback_evicted = 1,
        |changed| changed.screen_epoch = 1,
        |changed| changed.size_generation = 1,
        |changed| changed.alt_screen = true,
        |changed| changed.cwd_revision = 1,
        |changed| changed.clickable_local_targets = false,
        |changed| changed.clickable_bare_names = true,
        |changed| changed.clickable_path_max_chars = 10,
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = context();
        change(&mut changed);
        assert!(cache.lookup(&changed, &grid, no_link_lookup).is_none(), "change {index} misses");
    }
    assert!(cache.lookup(&context(), &grid, no_link_lookup).is_some());
    cache.clear();
    assert!(cache.is_empty() && cache.lookup(&context(), &grid, no_link_lookup).is_none());
}
