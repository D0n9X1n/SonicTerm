use super::*;
use crate::app::App;
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};

/// Parser with a 20×3 screen and `limit` history rows.
fn bounded_parser(limit: usize) -> Parser {
    let mut parser = Parser::new(Grid::new(20, 3));
    parser.grid_mut().set_scrollback_limit(limit);
    parser
}

/// Print one `line NNN` row per number, each ending in CRLF.
fn print_lines(parser: &mut Parser, lines: std::ops::Range<u32>) {
    for line in lines {
        parser.advance(format!("line {line:03}\r\n").as_bytes());
    }
}

/// Text of absolute row `abs`, without trailing blank cells.
fn text_at(grid: &Grid, abs: u64) -> String {
    let text = grid.row_at_abs(abs).map(|row| row.iter().map(|cell| cell.ch).collect::<String>());
    text.unwrap_or_default().trim_end_matches([' ', '\0']).to_owned()
}

/// A fresh anchor pinned to `row`, measured against `parser`'s current grid.
fn pinned(parser: &Parser, row: u64) -> (ViewportAnchor, Option<u64>) {
    let mut anchor = ViewportAnchor::default();
    let mut field = None;
    anchor.set(&mut field, Some(row), ViewportBaseline::of(parser.grid()));
    (anchor, field)
}

/// Reconcile `anchor` against `parser`'s current grid.
fn resolve_on(
    anchor: &mut ViewportAnchor,
    field: &mut Option<u64>,
    parser: &Parser,
) -> Option<u64> {
    anchor.reconcile(field, ViewportBaseline::of(parser.grid()))
}

/// Give `pane_id` a 20×3 screen, `limit` history rows, and `line NNN` output.
fn seed_history(app: &App, pane_id: u64, limit: usize, lines: std::ops::Range<u32>) {
    let pane = app.pane_by_id(pane_id).expect("seeded pane");
    let mut parser = pane.parser.lock();
    parser.resize(20, 3);
    parser.grid_mut().set_scrollback_limit(limit);
    print_lines(&mut parser, lines);
}

/// Text of absolute row `abs` in `pane_id`'s grid.
fn pane_text_at(app: &App, pane_id: u64, abs: u64) -> String {
    let parser = app.pane_by_id(pane_id).expect("seeded pane").parser.lock();
    text_at(parser.grid(), abs)
}

#[test]
fn full_history_append_keeps_the_pinned_text_on_top() {
    // At the history cap one appended line evicts the oldest row; the view keeps its text.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    assert_eq!(parser.grid().scrollback_evicted(), 6);
    let (mut anchor, mut field) = pinned(&parser, 4);
    let pinned_text = text_at(parser.grid(), 4);
    assert_eq!(pinned_text, "line 010");
    print_lines(&mut parser, 18..19);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(3));
    assert_eq!(field, Some(3), "the compatibility field carries the rebased row");
    assert_eq!(text_at(parser.grid(), 3), pinned_text);
}

#[test]
fn one_row_evictions_between_frames_shift_the_pin_by_their_total() {
    // Several one-row FIFO evictions between two frames move the pin by their total, not by one.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 7);
    let pinned_text = text_at(parser.grid(), 7);
    print_lines(&mut parser, 18..23);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(2));
    assert_eq!(text_at(parser.grid(), 2), pinned_text);
}

#[test]
fn cell_budget_trim_rebases_the_pin_by_the_rows_it_drains_at_once() {
    // A resize that shrinks the history cell budget drains many rows in one grid operation; the
    // pin rebases by exactly that delta and keeps its text. Blank rows stay compressed.
    let mut parser = bounded_parser(2_000);
    for line in 0..1_200u32 {
        let text = if line == 1_100 { "pinned history row" } else { "" };
        parser.advance(format!("{text}\r\n").as_bytes());
    }
    assert_eq!(parser.grid().scrollback_evicted(), 0);
    assert_eq!(text_at(parser.grid(), 1_100), "pinned history row");
    let (mut anchor, mut field) = pinned(&parser, 1_100);
    parser.resize(1_000, 3);
    let delta = parser.grid().scrollback_evicted();
    assert!(delta > 1, "one resize drained {delta} rows at once");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(1_100 - delta));
    assert_eq!(text_at(parser.grid(), 1_100 - delta), "pinned history row");
}

#[test]
fn evicted_pin_clamps_to_the_oldest_retained_row() {
    // A pinned row that left history clamps to the oldest retained row and stays there.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 1);
    print_lines(&mut parser, 18..23);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(0));
    assert_eq!(text_at(parser.grid(), 0), "line 011");
    print_lines(&mut parser, 23..25);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(0));
}

#[test]
fn repeated_resolution_never_double_subtracts() {
    // Resolving again against an unchanged eviction count is a no-op, including at row zero.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 6);
    let pinned_text = text_at(parser.grid(), 6);
    print_lines(&mut parser, 18..21);
    let now = ViewportBaseline::of(parser.grid());
    assert_eq!(anchor.resolve(field, now), Some(3));
    assert_eq!(anchor.resolve(field, now), Some(3), "a preview commits nothing");
    assert_eq!(anchor.reconcile(&mut field, now), Some(3));
    assert_eq!(anchor.reconcile(&mut field, now), Some(3));
    assert_eq!(text_at(parser.grid(), 3), pinned_text);
    print_lines(&mut parser, 21..24);
    let now = ViewportBaseline::of(parser.grid());
    assert_eq!(anchor.reconcile(&mut field, now), Some(0));
    assert_eq!(anchor.reconcile(&mut field, now), Some(0), "row zero is a real pin");
    assert_eq!(text_at(parser.grid(), 0), pinned_text);
}

#[test]
fn lowered_history_limit_rebases_or_clamps_the_pin() {
    // Trimming history keeps a surviving pin's text and clamps one whose row was trimmed.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut kept, mut kept_field) = pinned(&parser, 8);
    let (mut lost, mut lost_field) = pinned(&parser, 2);
    let kept_text = text_at(parser.grid(), 8);
    parser.grid_mut().set_scrollback_limit(4);
    assert_eq!(resolve_on(&mut kept, &mut kept_field, &parser), Some(2));
    assert_eq!(text_at(parser.grid(), 2), kept_text);
    assert_eq!(resolve_on(&mut lost, &mut lost_field, &parser), Some(0));
}

#[test]
fn erased_history_follows_the_tail_and_keeps_a_screen_pin() {
    // CSI 3 J erases history: a history pin follows the tail, a live-screen pin keeps its row.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut history, mut history_field) = pinned(&parser, 4);
    let (mut screen, mut screen_field) = pinned(&parser, 10);
    let screen_text = text_at(parser.grid(), 10);
    parser.advance(b"\x1b[3J");
    assert_eq!(parser.grid().scrollback_len(), 0);
    assert_eq!(resolve_on(&mut history, &mut history_field, &parser), None);
    assert_eq!(resolve_on(&mut screen, &mut screen_field, &parser), Some(0));
    assert_eq!(text_at(parser.grid(), 0), screen_text);
}

#[test]
fn alternate_round_trip_rebases_the_suspended_primary_pin() {
    // The alternate screen suspends the primary pin; returning rebases it by the rows trimmed.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 6);
    let pinned_text = text_at(parser.grid(), 6);
    parser.advance(b"\x1b[?1049h");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None, "alternate shows its tail");
    parser.advance(b"alt output\r\n");
    parser.grid_mut().set_scrollback_limit(7);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None);
    parser.advance(b"\x1b[?1049l");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(3));
    assert_eq!(text_at(parser.grid(), 3), pinned_text);
}

#[test]
fn unobserved_alternate_round_trip_still_rebases_the_pin() {
    // A round trip no frame observed keeps primary history continuous, so the full delta applies.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 6);
    let pinned_text = text_at(parser.grid(), 6);
    parser.advance(b"\x1b[?1049h");
    parser.grid_mut().set_scrollback_limit(7);
    parser.advance(b"\x1b[?1049l");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(3));
    assert_eq!(text_at(parser.grid(), 3), pinned_text);
}

#[test]
fn replaced_alternate_screen_drops_its_pin_but_keeps_the_primary() {
    // A different alternate incarnation resets its own pin; the suspended primary pin survives.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 6);
    let pinned_text = text_at(parser.grid(), 6);
    parser.advance(b"\x1b[?1049h");
    anchor.set(&mut field, Some(0), ViewportBaseline::of(parser.grid()));
    assert_eq!(field, Some(0));
    parser.advance(b"\x1b[?1049l\x1b[?1049h");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None);
    parser.advance(b"\x1b[?1049l");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(6));
    assert_eq!(text_at(parser.grid(), 6), pinned_text);
}

#[test]
fn release_follows_the_tail_on_every_screen() {
    // Submitting input returns the whole pane to live output, including a suspended primary pin.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 6);
    parser.advance(b"\x1b[?1049h");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None);
    assert!(!anchor.release(&mut field), "the alternate view already shows its tail");
    parser.advance(b"\x1b[?1049l");
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None, "no primary pin returns");
    let (mut anchor, mut field) = pinned(&parser, 6);
    assert!(anchor.release(&mut field));
    assert_eq!(field, None);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None);
}

#[test]
fn external_assignment_is_adopted_at_the_current_count() {
    // A legacy field write pins at the eviction count it is first seen at, then rebases normally.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 2);
    assert_eq!(field, Some(2));
    print_lines(&mut parser, 18..20);
    field = Some(5);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(5), "adopted, not rebased");
    let adopted_text = text_at(parser.grid(), 5);
    print_lines(&mut parser, 20..22);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), Some(3));
    assert_eq!(text_at(parser.grid(), 3), adopted_text);
    field = None;
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None, "None follows the tail");
    print_lines(&mut parser, 22..23);
    assert_eq!(resolve_on(&mut anchor, &mut field, &parser), None);
}

#[test]
fn identical_assignment_is_not_a_repin_but_the_setter_is() {
    // Assigning the value the field already holds is unobservable; the explicit setter repins.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut assigned, mut assigned_field) = pinned(&parser, 5);
    let (mut repinned, mut repinned_field) = pinned(&parser, 5);
    print_lines(&mut parser, 18..20);
    assert_eq!(assigned_field, Some(5));
    assigned_field = Some(5);
    let now = ViewportBaseline::of(parser.grid());
    repinned.set(&mut repinned_field, Some(5), now);
    assert_eq!(assigned.reconcile(&mut assigned_field, now), Some(3), "still the first row");
    assert_eq!(repinned.reconcile(&mut repinned_field, now), Some(5), "repinned at the count");
}

#[test]
fn replaced_grid_resets_the_anchor() {
    // A backwards eviction count means a different grid; no recorded row rebases onto it.
    let mut parser = bounded_parser(10);
    print_lines(&mut parser, 0..18);
    let (mut anchor, mut field) = pinned(&parser, 4);
    let mut fresh = bounded_parser(10);
    print_lines(&mut fresh, 0..12);
    assert!(fresh.grid().scrollback_evicted() < parser.grid().scrollback_evicted());
    assert_eq!(resolve_on(&mut anchor, &mut field, &fresh), None);
}

#[test]
fn inactive_tab_output_keeps_the_pinned_row() {
    // Output into a background tab rebases its pane, so reactivating the tab shows the same text.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("reading");
    seed_history(&app, pane_id, 10, 0..18);
    app.scroll_pane(pane_id, -6);
    let pinned_text = pane_text_at(&app, pane_id, 4);
    app.__test_seed_tab("busy");
    assert_eq!(app.main().unwrap().tabs.active_index(), 1);
    let parser = app.pane_by_id(pane_id).unwrap().parser.clone();
    print_lines(&mut parser.lock(), 18..21);
    app.__test_invoke_activate_main_tab(0);
    assert_eq!(app.main().unwrap().tabs.active_index(), 0);
    let window = app.main().expect("main window");
    let (view_top, ..) = window.viewport_row_selection_state(0).expect("active pane");
    assert_eq!(view_top, 1);
    assert_eq!(pane_text_at(&app, pane_id, view_top), pinned_text);
}

#[test]
fn transferred_tab_keeps_its_pinned_row_after_activation() {
    // A real tab transfer carries the pane's anchor; after activating the destination tab and
    // more output, the destination window's hit-test top shows the pinned history text.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("moved");
    app.__test_seed_tab("remaining");
    let child = app.__test_seed_child_window(&["destination"]);
    app.registry.windows.get_mut(&child).unwrap().test_pane_viewport =
        Some((sonicterm_ui::pane::Rect { x: 0.0, y: 0.0, w: 200.0, h: 60.0 }, 10.0, 20.0));
    seed_history(&app, pane_id, 10, 0..18);
    app.scroll_pane(pane_id, -6);
    let pinned_text = pane_text_at(&app, pane_id, 4);
    app.transfer_tab(None, 0, Some(child), 1).expect("tab transfer");
    app.__test_invoke_activate_tab_in_child(child, 1);
    assert_eq!(app.registry.windows[&child].tabs.active_index(), 1);
    assert_eq!(app.registry.windows[&child].tab_states[1].active_pane, pane_id);
    let parser = app.pane_by_id(pane_id).unwrap().parser.clone();
    // Whatever size the destination gives the pane, print until two more rows are evicted.
    let start = parser.lock().grid().scrollback_evicted();
    let mut line = 18u32;
    while parser.lock().grid().scrollback_evicted() < start + 2 && line < 80 {
        parser.lock().advance(format!("line {line:03}\r\n").as_bytes());
        line += 1;
    }
    let evicted = parser.lock().grid().scrollback_evicted();
    assert_eq!(evicted, 8, "the pin was measured at 6 evictions and output evicted two more");
    let destination = &app.registry.windows[&child];
    let (view_top, ..) = destination.viewport_row_selection_state(0).expect("active pane");
    assert_eq!(view_top, 2);
    assert_eq!(pane_text_at(&app, pane_id, view_top), pinned_text);
}

/// Count only reconciliation, not pane setup, locking, output or assertions. IDs share their
/// low bits so indexing by layout position or a narrowed ID cannot substitute for exact lookup.
#[test]
fn held_frame_viewports_allocate_only_for_pins() {
    use crate::app::{media::InlineMediaPool, PaneMap};
    use crate::lib_tests::CountAllocations;
    use parking_lot::Mutex;
    use std::sync::Arc;

    let costs = [1_u64, 4, 32].map(|count| {
        let pool = InlineMediaPool::new();
        let mut panes = PaneMap::default();
        let parsers: Vec<_> = (1..=count)
            .map(|index| {
                let pane_id = (index << 32) | 7_u64;
                let mut parser = bounded_parser(10);
                print_lines(&mut parser, 0..18);
                let parser = Arc::new(Mutex::new(parser));
                panes.attach_new(
                    pane_id,
                    PaneState::new_with_media_pool(Arc::clone(&parser), None, &pool),
                );
                (pane_id, parser)
            })
            .collect();
        let mut held: Vec<_> = parsers.iter().map(|(id, parser)| (*id, parser.lock())).collect();
        let (active, parser) = held.last().unwrap();
        let active = *active;
        let first = held[0].0;
        let unknown = 7;
        let measure = |panes: &mut PaneMap, held: &[(u64, parking_lot::MutexGuard<'_, Parser>)]| {
            let counter = CountAllocations::start();
            let frame = reconcile_held_viewports(
                panes,
                held.iter().map(|(id, guard)| (*id, &**guard)),
                active,
            );
            (std::hint::black_box(frame), counter.count())
        };
        let (tail, cold) = measure(&mut panes, &held);
        assert_eq!(tail.active, None);
        assert!(held.iter().all(|(id, _)| tail.of(*id).is_none()));
        let (_, warm) = measure(&mut panes, &held);

        // The active pane is last. A sibling pins row zero while the others follow the tail.
        let pane = panes.get_mut(&active).unwrap();
        pane.set_viewport_top_at(ViewportBaseline::of(parser.grid()), Some(4));
        let original = text_at(parser.grid(), 4);
        if first != active {
            panes.get_mut(&first).unwrap().viewport_top_abs = Some(0);
        }
        print_lines(&mut held.last_mut().unwrap().1, 18..21);
        let (mixed, pinned) = measure(&mut panes, &held);
        assert!(pinned > 0, "a real pinned frame must exercise the counter");
        assert_eq!(mixed.active, Some(1));
        assert_eq!(mixed.of(unknown), None);
        assert_eq!(text_at(held.last().unwrap().1.grid(), 1), original);
        for &(id, _) in &held {
            let expected = if id == active {
                Some(1)
            } else if id == first {
                Some(0)
            } else {
                None
            };
            assert_eq!(mixed.of(id), expected);
            assert_eq!(panes[&id].viewport_top_abs, expected);
        }

        // Erasing all history makes the active pin resolve to tail. A direct compatibility
        // write releases the other pin. Both must commit, even if no row stays pinned.
        held.last_mut().unwrap().1.advance(b"\x1b[3J");
        let writes = panes[&first].viewport_anchor.write_generation();
        if first != active {
            panes.get_mut(&first).unwrap().viewport_top_abs = None;
        }
        let (restored, released) = measure(&mut panes, &held);
        assert_eq!(restored.active, None);
        for &(id, _) in &held {
            assert_eq!(restored.of(id), None);
            assert_eq!(panes[&id].viewport_top_abs, None);
        }
        if first != active {
            assert_eq!(panes[&first].viewport_anchor.write_generation(), writes + 1);
            assert_eq!(mixed.of(first), Some(0), "the earlier frame keeps its real zero pin");
        }
        assert_eq!(mixed.of(active), Some(1));
        [cold, warm, released]
    });
    assert_eq!(costs, [[0; 3]; 3], "[initial tail, warm tail, restored tail] for 1, 4, 32 panes");
}

/// An alternate frame follows the tail without allocating, but it must still suspend the
/// primary pin. Trimming the saved history moves that pin before the primary returns.
#[test]
fn held_frame_viewports_restore_a_suspended_pin_after_all_tail_frames() {
    use crate::lib_tests::CountAllocations;
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let active = app.__test_seed_tab("reading");
    seed_history(&app, active, 10, 0..18);
    let parser = app.pane_by_id(active).unwrap().parser.clone();
    let panes = &mut app.main_mut().unwrap().panes;
    panes.get_mut(&active).unwrap().pin_viewport_top(Some(6));
    let mut held = parser.lock();
    let original = text_at(held.grid(), 6);
    assert_eq!(original, "line 012");
    let primary = reconcile_held_viewports(panes, [(active, &*held)], active);
    assert_eq!((primary.active, primary.of(active)), (Some(6), Some(6)));

    held.advance(b"\x1b[?1049h");
    assert!(held.grid().is_alt());
    let costs = [false, true].map(|trim| {
        if trim {
            held.grid_mut().set_scrollback_limit(7);
        }
        let counter = CountAllocations::start();
        let frame = reconcile_held_viewports(panes, [(active, &*held)], active);
        let allocations = counter.count();
        drop(counter);
        assert_eq!((frame.active, frame.of(active)), (None, None));
        assert_eq!(panes[&active].viewport_top_abs, None);
        allocations
    });
    held.advance(b"\x1b[?1049l");
    assert!(!held.grid().is_alt());
    let restored = reconcile_held_viewports(panes, [(active, &*held)], active);
    assert_eq!((restored.active, restored.of(active)), (Some(3), Some(3)));
    assert_eq!(panes[&active].viewport_top_abs, Some(3));
    assert_eq!(text_at(held.grid(), restored.active.unwrap()), original);
    assert_eq!(costs, [0, 0], "alternate tail before and after primary trimming");
}

/// A sibling at the oldest history row is pinned, but neither a later active pane at the
/// live tail nor an unknown ID may inherit that pin.
#[test]
fn held_frame_viewports_distinguish_an_active_tail_from_a_zero_pinned_sibling() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let owner = app.__test_seed_child_window(&["reading"]);
    let sibling = app.__test_child_active_pane(owner).unwrap();
    assert!(app.__test_child_split_active_right(owner));
    let active = app.__test_child_active_pane(owner).unwrap();
    assert_ne!(active, sibling);
    seed_history(&app, sibling, 10, 0..18);
    let panes = &mut app.registry.windows.get_mut(&owner).unwrap().panes;
    panes.get_mut(&sibling).unwrap().pin_viewport_top(Some(0));
    let first = panes[&sibling].parser.clone();
    let last = panes[&active].parser.clone();
    let first = first.lock();
    let last = last.lock();
    let frame = reconcile_held_viewports(panes, [(sibling, &*first), (active, &*last)], active);
    assert_eq!(frame.of(sibling), Some(0));
    assert_eq!(frame.of(active), None);
    assert_eq!(frame.active, None);
    assert_eq!(frame.of(u64::MAX), None);
}

#[test]
fn one_reconcile_pass_feeds_frame_selection_search_and_scrollbar_one_top() {
    // One held-frame reconcile returns the per-pane and window frame projections; hit-testing,
    // a search committed afterwards, and scrollbar paging read the same rebased row.
    for child in [false, true] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        app.__test_seed_tab("main");
        let window = if child {
            app.__test_seed_child_window(&["child"])
        } else {
            app.registry.main_window_id.unwrap()
        };
        let pane_id = app.registry.windows[&window].tab_states[0].active_pane;
        let parser = app.registry.windows[&window].panes[&pane_id].parser.clone();
        {
            let mut parser = parser.lock();
            parser.resize(20, 3);
            parser.grid_mut().set_scrollback_limit(10);
            for line in 0..18u32 {
                let word = if line % 3 == 0 { "needle" } else { "other" };
                parser.advance(format!("{word} {line:03}\r\n").as_bytes());
            }
        }
        let pane = app.registry.windows.get_mut(&window).unwrap().panes.get_mut(&pane_id).unwrap();
        pane.pin_viewport_top(Some(4));
        for line in 18..21u32 {
            parser.lock().advance(format!("other {line:03}\r\n").as_bytes());
        }
        let frame = {
            let held = parser.lock();
            let state = app.registry.windows.get_mut(&window).unwrap();
            reconcile_held_viewports(&mut state.panes, [(pane_id, &*held)], pane_id)
        };
        assert_eq!(frame.of(pane_id), Some(1), "per-pane frame projection");
        assert_eq!(frame.active, Some(1), "window frame projection");
        assert_eq!(app.registry.windows[&window].panes[&pane_id].viewport_top_abs, Some(1));
        let state = &app.registry.windows[&window];
        let (view_top, ..) = state.viewport_row_selection_state(0).expect("active pane");
        assert_eq!(Some(view_top), frame.active, "hit-testing reads the frame's top");
        if child {
            assert!(app.open_search_in_child(window));
        } else {
            app.open_search();
        }
        assert!(app.search_handle_ime_commit(window, "needle"));
        let search = app.registry.windows[&window].tab_states[0].search.as_ref().expect("search");
        let current = search.current.map(|index| search.matches[index].row);
        // Needles sit at rows 0, 3 and 6; the rebased view shows rows 1-3, a stale one 4-6.
        assert_eq!(current, Some(3), "search anchors in the rebased viewport");
        if child {
            app.scrollbar_track_page_in_child(window, false);
        } else {
            app.scrollbar_track_page(false);
        }
        // A page up from row 1 reaches row 0; one from the stale row 4 would stop at row 1.
        assert_eq!(app.registry.windows[&window].panes[&pane_id].viewport_top_abs, Some(0));
    }
}

#[test]
fn config_reload_trim_rebases_the_pinned_row() {
    // Lowering `terminal.scrollback` trims history and rebases the view in the same reload.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    seed_history(&app, pane_id, 10, 0..18);
    app.scroll_pane(pane_id, -2);
    let pinned_text = pane_text_at(&app, pane_id, 8);
    let mut reloaded = app.config.clone();
    reloaded.terminal.scrollback = 4;
    app.apply_new_config(reloaded);
    assert_eq!(app.pane_by_id(pane_id).unwrap().viewport_top_abs, Some(2));
    assert_eq!(pane_text_at(&app, pane_id, 2), pinned_text);
}

#[test]
fn pin_viewport_top_repins_the_same_index() {
    // The public setter measures an unchanged index against the current count; assignment cannot.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    seed_history(&app, pane_id, 10, 0..18);
    app.scroll_pane(pane_id, -6);
    let parser = app.pane_by_id(pane_id).unwrap().parser.clone();
    print_lines(&mut parser.lock(), 18..20);
    let pane = app.main_mut().unwrap().panes.get_mut(&pane_id).unwrap();
    assert_eq!(pane.viewport_top_abs, Some(4), "not reconciled yet");
    pane.pin_viewport_top(Some(4));
    let repinned_text = text_at(parser.lock().grid(), 4);
    print_lines(&mut parser.lock(), 20..21);
    assert_eq!(pane.reconcile_viewport(parser.lock().grid()), Some(3));
    assert_eq!(text_at(parser.lock().grid(), 3), repinned_text);
}

/// Run `act` while another thread holds `pane_id`'s parser, as the VT worker does during a large
/// parse, and assert it did not wait for the release.
fn while_the_parser_is_held(app: &mut App, pane_id: u64, act: impl FnOnce(&mut App)) {
    let parser = std::sync::Arc::clone(&app.pane_by_id(pane_id).unwrap().parser);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = parser.lock();
        held_tx.send(()).unwrap();
        // A regression waits here instead of forever, and fails the bound below.
        let _ = release_rx.recv_timeout(Duration::from_secs(5));
    });
    held_rx.recv().unwrap();
    let started = std::time::Instant::now();
    act(app);
    let elapsed = started.elapsed();
    let _ = release_tx.send(());
    holder.join().unwrap();
    assert!(elapsed < Duration::from_secs(2), "the event loop waited {elapsed:?}");
}

/// Scrolling a pane whose parser is busy, in a main or a child window, applies every motion in
/// order at once, stays inside the history, and follows new output again at the bottom.
#[test]
fn a_busy_parser_never_delays_or_drops_a_scroll() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let main_pane = app.__test_seed_tab("main");
    let child = app.__test_seed_child_window(&["child"]);
    let child_pane = app.__test_child_active_pane(child).unwrap();
    for pane_id in [main_pane, child_pane] {
        // Lines 0 to 11 on 3 rows leave 10 history rows.
        seed_history(&app, pane_id, 100, 0..12);
        let scroll = |app: &mut App, lines| {
            if pane_id == main_pane {
                app.scroll_pane(pane_id, lines);
            } else {
                let mode = app.config.appearance.scrollbar;
                let window = app.registry.windows.get_mut(&child).unwrap();
                crate::app::child_window::scroll_child_pane(window, pane_id, lines, mode);
            }
        };
        let top = |app: &App| app.pane_by_id(pane_id).unwrap().viewport_top_abs;
        scroll(&mut app, -2);
        assert_eq!(top(&app), Some(8), "a free parser is measured directly");
        while_the_parser_is_held(&mut app, pane_id, |app| {
            // Past the oldest row and back: the turn counts from the edge, not from the excess.
            for (lines, expected) in [(-3, Some(5)), (-99, Some(0)), (4, Some(4)), (99, None)] {
                scroll(app, lines);
                assert_eq!(top(app), expected, "pane {pane_id} by {lines}");
            }
            scroll(app, -1);
        });
        assert_eq!(top(&app), Some(9));
    }
}

/// Output that evicts history while the parser was busy moves the scrolled row with its text.
#[test]
fn a_scroll_measured_before_an_eviction_keeps_its_text() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    seed_history(&app, pane_id, 10, 0..18);
    app.scroll_pane(pane_id, -1);
    let parser = std::sync::Arc::clone(&app.pane_by_id(pane_id).unwrap().parser);
    let text = pane_text_at(&app, pane_id, 7);
    let mut busy = parser.lock();
    print_lines(&mut busy, 18..20);
    // This thread holds the lock, so the scroll cannot see the two evictions.
    app.scroll_pane(pane_id, -2);
    drop(busy);
    let grid_top = {
        let guard = parser.lock();
        app.pane_by_id(pane_id).unwrap().resolved_view_top(guard.grid())
    };
    assert_eq!(pane_text_at(&app, pane_id, grid_top), text);
}

/// The alternate screen keeps no history, so a scroll moves nothing there, busy or not.
#[test]
fn a_scroll_on_the_alternate_screen_moves_nothing() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    seed_history(&app, pane_id, 100, 0..12);
    app.pane_by_id(pane_id).unwrap().parser.lock().advance(b"\x1b[?1049h");
    app.scroll_pane(pane_id, -2);
    assert_eq!(app.pane_by_id(pane_id).unwrap().viewport_top_abs, None);
    while_the_parser_is_held(&mut app, pane_id, |app| app.scroll_pane(pane_id, -2));
    assert_eq!(app.pane_by_id(pane_id).unwrap().viewport_top_abs, None);
}

/// Scrolling back while the parser is busy and no history is known yet stops following the tail:
/// the rows on screen stay there once the output has pushed them into history. If it pushed none,
/// the view follows the tail as before, so later output is still seen.
#[test]
fn a_scroll_back_before_any_history_holds_the_rows_on_screen() {
    for (lines, expected) in [(2..6, Some(0)), (2..3, None)] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        let pane_id = app.__test_seed_tab("main");
        // Lines 0 and 1 with the cursor's row below them fill the 3 rows.
        seed_history(&app, pane_id, 100, 0..2);
        let parser = std::sync::Arc::clone(&app.pane_by_id(pane_id).unwrap().parser);
        app.main_mut().unwrap().panes.get_mut(&pane_id).unwrap().pin_viewport_top(None);
        let mut busy = parser.lock();
        let grew = lines.len() > 1;
        if grew {
            print_lines(&mut busy, lines);
        }
        app.scroll_pane(pane_id, -1);
        app.scroll_pane(pane_id, -1);
        let pane = app.main_mut().unwrap().panes.get_mut(&pane_id).unwrap();
        assert_eq!(pane.reconcile_viewport(busy.grid()), expected, "grew: {grew}");
        print_lines(&mut busy, 6..9);
        assert_eq!(pane.reconcile_viewport(busy.grid()), expected, "grew: {grew}, later output");
    }
}

/// A pane that was never measured or shown has no view to move, so a scroll there returns without
/// waiting for its busy parser.
#[test]
fn scrolling_a_pane_never_shown_does_not_wait() {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let pane_id = app.__test_seed_tab("main");
    let pane = app.main_mut().unwrap().panes.get_mut(&pane_id).unwrap();
    pane.viewport_anchor = Default::default();
    pane.publication.deactivate();
    assert!(pane.display_view().is_none());
    while_the_parser_is_held(&mut app, pane_id, |app| app.scroll_pane(pane_id, -2));
    assert_eq!(app.pane_by_id(pane_id).unwrap().viewport_top_abs, None);
}
