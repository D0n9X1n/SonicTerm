//! Everything a window holds by row and column stays on its text when a pane gets another width.

use std::sync::Arc;

use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_grid::grid::Grid;
use sonicterm_render_model::InlineImage;
use sonicterm_ui::copy_mode::{CopyModeState, QuickSelectState};
use sonicterm_ui::pane::Rect;
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::Selection;

use crate::app::{resize_panes_to_rects, App, WindowState};

/// A window with one pane of `cols` × `rows` cells that printed `text`.
fn window_with(app: &mut App, cols: u16, rows: u16, text: &str) -> u64 {
    let pane = app.__test_seed_tab("main");
    let window = app.main_mut().unwrap();
    let parser = window.panes[&pane].parser.clone();
    let mut parser = parser.lock();
    parser.resize(cols, rows);
    parser.advance(text.replace('\n', "\r\n").as_bytes());
    pane
}

fn app() -> App {
    App::new(Theme::default(), Config::default(), Keymap::default())
}

/// Give the pane a rectangle of exactly `cols` × `rows` cells.
fn resize(window: &mut WindowState, pane: u64, cols: u16, rows: u16) {
    let rect = Rect::new(0.0, 0.0, f32::from(cols) * 10.0, f32::from(rows) * 20.0);
    resize_panes_to_rects(window, &[(pane, rect)], 10.0, 20.0, [0.0; 4]);
}

/// The characters from absolute row `row` and column `col` on.
fn text_at(grid: &Grid, (row, col): (u64, u16), count: usize) -> String {
    let row = grid.row_at_abs(row).expect("a retained row");
    row.iter().skip(usize::from(col)).take(count).map(|cell| cell.ch).collect()
}

/// Six lines, the third of which takes several rows on a narrow pane.
const TEXT: &str = "first\nsecond\nabcdefghijklmnopqrstuvwxyz\nfourth\nfifth\nsixth";

/// A selection copies the same text after its line wrapped differently, and the drag anchor in it moves
/// too. One whose text changed before the resize is not kept.
#[test]
fn a_selection_keeps_its_text() {
    let mut app = app();
    let pane = window_with(&mut app, 30, 6, TEXT);
    let window = app.main_mut().unwrap();
    let parser = window.panes[&pane].parser.clone();
    let mut selection = Selection::new(2, 8);
    selection.extend(3, 3);
    let bind = |selection: Selection, grid: &Grid| {
        selection
            .with_content_state(pane, grid.content_seq(), false, grid.scrollback_evicted())
            .with_content_fingerprint(grid)
    };
    window.selection = Some(bind(selection, parser.lock().grid()));
    window.select_anchor = (2, 8);
    let copied = "ijklmnopqrstuvwxyz\nfour";
    assert_eq!(window.selection.unwrap().as_text(parser.lock().grid()), copied);
    for (cols, rows) in [(7, 6), (12, 3), (40, 9)] {
        let epoch = window.redraw.selection_epoch;
        resize(window, pane, cols, rows);
        let guard = parser.lock();
        let selection = window.selection.expect("the selection survives");
        assert_eq!(selection.as_text(guard.grid()), copied, "{cols}x{rows}");
        assert_eq!(text_at(guard.grid(), window.select_anchor, 1), "i");
        assert_ne!(window.redraw.selection_epoch, epoch, "older overlay work is revoked");
        let mut checked = selection;
        assert!(!sonicterm_ui::selection::revalidate_selection(&mut checked, pane, guard.grid()));
    }
    parser.lock().advance(b"\x1b[H\x1b[2J");
    resize(window, pane, 20, 9);
    let stale = window.selection.is_none_or(|mut selection| {
        sonicterm_ui::selection::revalidate_selection(&mut selection, pane, parser.lock().grid())
    });
    assert!(stale, "erased text cannot be copied");
}

/// A view scrolled into history keeps the character at its top left, and one that follows new output
/// still does.
#[test]
fn a_scrolled_view_keeps_its_first_character() {
    let mut app = app();
    let pane = window_with(&mut app, 30, 2, TEXT);
    let window = app.main_mut().unwrap();
    let parser = window.panes[&pane].parser.clone();
    resize(window, pane, 9, 2);
    assert_eq!(window.panes[&pane].resolved_viewport(parser.lock().grid()), None);
    // The view starts at the second row of the long line.
    window.panes.get_mut(&pane).unwrap().pin_viewport_top(Some(3));
    let top = |window: &WindowState| {
        let guard = parser.lock();
        let row = window.panes[&pane].resolved_viewport(guard.grid());
        row.map(|row| text_at(guard.grid(), (row, 0), 40))
    };
    assert_eq!(top(window).unwrap(), "jklmnopqr");
    resize(window, pane, 5, 2);
    assert_eq!(top(window).unwrap(), "fghij", "the row that has the character");
    resize(window, pane, 30, 2);
    assert!(top(window).unwrap().starts_with("abcdefghij"));
    // The row a full-screen program hides is moved as well.
    parser.lock().advance(b"\x1b[?1049h");
    assert_eq!(top(window), None);
    resize(window, pane, 6, 2);
    parser.lock().advance(b"\x1b[?1049l");
    assert_eq!(top(window).unwrap(), "abcdef");
    // A pane that shows all of its text has no history to look at. Windows' console keeps its first row, so
    // there the rows above it stay in history.
    resize(window, pane, 40, 20);
    assert_eq!(top(window).is_some(), cfg!(windows));
}

/// An image stays beside the text it was drawn at, on whichever side of a rewrapped line it is.
#[test]
fn an_image_stays_beside_its_text() {
    let mut app = app();
    let pane = window_with(&mut app, 30, 6, TEXT);
    let window = app.main_mut().unwrap();
    let parser = window.panes[&pane].parser.clone();
    let image = |row, col, id| InlineImage {
        id,
        row,
        col,
        scroll_mark: 0,
        width: 1,
        height: 1,
        bgra: Arc::from([0_u8; 4]),
        kitty: None,
    };
    *window.panes[&pane].inline_images.lock() =
        vec![image(1, 0, 1), image(2, 20, 2), image(4, 0, 3)];
    for (cols, rows) in [(8, 4), (30, 6), (13, 9)] {
        resize(window, pane, cols, rows);
        let guard = parser.lock();
        let grid = guard.grid();
        let first = grid.row_token(0).line;
        let beside: Vec<_> = window.panes[&pane]
            .inline_images
            .lock()
            .iter()
            .map(|image| {
                assert!(image.scroll_mark <= grid.lines_scrolled(), "the renderer draws it");
                let row = image.scroll_mark + u64::from(image.row) - first;
                text_at(grid, (row, image.col), 1)
            })
            .collect();
        assert_eq!(beside.concat(), "suf", "{cols}x{rows}");
    }
    // A new height leaves the list alone, so a frame that holds it copies nothing.
    let revision = window.panes[&pane].inline_images.lock().revision();
    resize(window, pane, 13, 4);
    assert_eq!(window.panes[&pane].inline_images.lock().revision(), revision);
}

/// The focused search match, the copy-mode cursor and the quick-select labels stay on their text.
#[test]
fn search_focus_and_copy_mode_stay_on_their_text() {
    let mut app = app();
    let link = "see https://example.com/some/long/path now";
    let pane =
        window_with(&mut app, 50, 6, &format!("needle\nxxxxxxxxxxxx needle\nneedle\n{link}"));
    let window = app.main_mut().unwrap();
    let parser = window.panes[&pane].parser.clone();
    let (mut search, mut copy_mode) = {
        let guard = parser.lock();
        let mut search = SearchState::new();
        search.bind_pane(pane);
        search.query = "needle".into();
        search.refresh(guard.grid());
        search.next();
        search.next();
        let mut copy_mode = CopyModeState::new_at((13, 1));
        copy_mode.quick_select = Some(QuickSelectState::from_viewport(guard.grid(), 0));
        (search, copy_mode)
    };
    assert_eq!(search.current, Some(1));
    assert_eq!(copy_mode.quick_select.as_ref().unwrap().hints[0].col_start, 4);
    copy_mode.anchor = Some((0, 2));
    window.tab_states[0].search = Some(search.clone());
    window.copy_mode = Some(copy_mode);
    for (cols, rows) in [(8, 9), (50, 4), (15, 5)] {
        resize(window, pane, cols, rows);
        let guard = parser.lock();
        let grid = guard.grid();
        let live = window.tab_states[0].search.as_mut().unwrap();
        live.maybe_refresh_for_revision(grid);
        assert_eq!((live.matches.len(), live.current), (3, Some(1)), "{cols}x{rows}");
        search = live.clone();
        let found = search.current_match().unwrap();
        assert_eq!(text_at(grid, (found.row.into(), found.col_start), 1), "n");
        let mode = window.copy_mode.as_ref().unwrap();
        let cell = |(col, row): (usize, usize)| text_at(grid, (row as u64, col as u16), 1);
        assert_eq!(cell(mode.cursor) + &cell(mode.anchor.unwrap()), "nn", "{cols}x{rows}");
        let state = mode.quick_select.as_ref().unwrap();
        let row = state.hint_row_now(&state.hints[0], grid.scrollback_evicted()).unwrap();
        assert_eq!(cell((state.hints[0].col_start, row)), "h");
        assert!(state.hints[0].col_end < usize::from(cols));
    }
}

/// A block selection stays only while its cells are still one rectangle: each row's part on a row of its
/// own, all in the same columns. Any other rectangle would copy text that was never selected.
#[test]
fn a_block_selection_never_covers_other_text() {
    let select = |text: &str, size: (u16, u16)| {
        let mut app = app();
        let pane = window_with(&mut app, 8, 6, text);
        let window = app.main_mut().unwrap();
        let parser = window.panes[&pane].parser.clone();
        let mut selection = Selection::new(0, 1);
        selection.extend(1, 2);
        selection.block = true;
        let guard = parser.lock();
        let grid = guard.grid();
        assert_eq!(selection.as_text(grid), "bc\njk");
        window.selection = Some(
            selection
                .with_content_state(pane, grid.content_seq(), false, 0)
                .with_content_fingerprint(grid),
        );
        drop(guard);
        resize(window, pane, size.0, size.1);
        let guard = parser.lock();
        window.selection.map(|selection| selection.as_text(guard.grid()))
    };
    let long = "abcdefgh\nijklmnop\n1\n2\n3\n4";
    assert_eq!(select(long, (4, 9)), None, "both rows wrapped, so other rows lie between them");
    assert_eq!(select(long, (2, 9)), None, "the parts themselves wrapped");
    let kept = Some("bc\njk".to_owned());
    assert_eq!(select(long, (12, 3)), kept, "the rows moved together");
    assert_eq!(select("abc\nijk\n1\n2\n3\n4", (4, 6)), kept, "no row wrapped");
    // The part of one row moved to another column.
    assert_eq!(select("abc\nijk", (2, 6)), None);
}

/// Rows below a cursor high on the screen are cut when the pane gets lower. Their images and labels go
/// with them and do not come back when it is higher again, and copy mode stays on a row there is.
#[test]
fn what_names_a_cut_row_goes_with_it() {
    let text = "http://top.co\n\n\n\nhttp://low.co\nend";
    let image = |row, id, kitty| InlineImage {
        id,
        row,
        col: 0,
        scroll_mark: 0,
        width: 1,
        height: 1,
        bgra: Arc::from([0_u8; 4]),
        kitty,
    };
    let tag = sonicterm_render_model::KittyTag {
        image_id: 7,
        image_number: 0,
        placement_id: 2,
        show: sonicterm_render_model::KittyShow::Anchored { cols: 1, rows: 1 },
        source_px: (1, 1),
        source_rect: [0, 0, 1, 1],
    };
    for (cols, alt) in [(20, ""), (12, ""), (20, "\x1b[?1049h")] {
        let mut app = app();
        let pane = window_with(&mut app, 20, 6, &format!("{alt}{text}\x1b[H"));
        let window = app.main_mut().unwrap();
        let parser = window.panes[&pane].parser.clone();
        let mark = parser.lock().grid().lines_scrolled();
        let mut images = vec![image(0, 1, None), image(4, 2, None), image(5, 3, Some(tag))];
        images.iter_mut().for_each(|image| image.scroll_mark = mark);
        *window.panes[&pane].inline_images.lock() = images;
        let mut mode = CopyModeState::new_at((3, 5));
        mode.anchor = Some((0, 4));
        mode.quick_select = Some(QuickSelectState::from_viewport(parser.lock().grid(), 0));
        assert_eq!(mode.quick_select.as_ref().unwrap().hints.len(), 2);
        window.copy_mode = Some(mode);
        resize(window, pane, cols, 3);
        resize(window, pane, cols, 6);
        let list = window.panes[&pane].inline_images.lock();
        let shown: Vec<_> =
            list.iter().filter(|image| image.draws_at_anchor()).map(|image| image.id).collect();
        assert_eq!(shown, [1], "{cols} {alt:?}");
        assert!(list.iter().any(|image| image.id == 3), "a kitty image keeps its data");
        assert_eq!(list.len(), 2);
        drop(list);
        let mode = window.copy_mode.as_ref().unwrap();
        assert_eq!((mode.cursor, mode.anchor), ((3, 2), None), "{cols} {alt:?}");
        let hints: Vec<_> =
            mode.quick_select.as_ref().unwrap().hints.iter().map(|hint| &hint.text).collect();
        assert_eq!(hints, ["http://top.co"]);
    }
    // Quick select without a label left ends.
    let mut app = app();
    let pane = window_with(&mut app, 20, 6, "\n\n\n\nhttp://low.co\x1b[H");
    let window = app.main_mut().unwrap();
    let mut mode = CopyModeState::new_at((0, 0));
    let hints = QuickSelectState::from_viewport(window.panes[&pane].parser.lock().grid(), 0);
    mode.quick_select = Some(hints);
    window.copy_mode = Some(mode);
    resize(window, pane, 20, 3);
    assert_eq!(window.copy_mode, None);
}

/// The text of a selection, and its start and end.
type Selected = (String, (u64, u16), (u64, u16));

/// The text and the ends of what `selection` covers in `pane`, after a resize to each of `sizes`.
fn selected_after(
    cols: u16,
    text: &str,
    selection: Selection,
    sizes: &[(u16, u16)],
) -> Vec<Option<Selected>> {
    let mut app = app();
    let pane = window_with(&mut app, cols, 6, text);
    let window = app.main_mut().unwrap();
    let parser = window.panes[&pane].parser.clone();
    {
        let guard = parser.lock();
        let grid = guard.grid();
        let bound = selection.with_content_state(pane, grid.content_seq(), false, 0);
        window.selection = Some(bound.with_content_fingerprint(grid));
    }
    let mut seen = Vec::new();
    for &(cols, rows) in sizes {
        resize(window, pane, cols, rows);
        let guard = parser.lock();
        let live = window.selection.filter(|selection| !selection.is_empty());
        seen.push(live.map(|live| (live.as_text(guard.grid()), live.start, live.end)));
    }
    seen
}

fn drag(start: (u64, u16), end: (u64, u16)) -> Selection {
    let mut selection = Selection::new(start.0, start.1);
    selection.extend(end.0, end.1);
    selection
}

/// Both cells of a wide character are one cell in a pane of one column. The selection stays, and covers both
/// again when there is room.
#[test]
fn a_selected_wide_character_stays_selected_in_one_column() {
    let whole = |text: &str, start, end| Some((text.to_owned(), start, end));
    let sizes = [(1, 6), (8, 6)];
    assert_eq!(
        selected_after(8, "中", drag((0, 0), (0, 1)), &sizes),
        [whole("中", (0, 0), (0, 0)), whole("中", (0, 0), (0, 1))]
    );
    assert_eq!(
        selected_after(8, "x中文", drag((0, 4), (0, 0)), &sizes),
        [whole("x中文", (2, 0), (0, 0)), whole("x中文", (0, 4), (0, 0))],
        "dragged to the left"
    );
    assert_eq!(
        selected_after(8, "中\n文", Selection::block((0, 0), (1, 1)), &sizes),
        [whole("中\n文", (0, 0), (1, 0)), whole("中\n文", (0, 0), (1, 1))]
    );
    // A click selected nothing and still does not.
    assert_eq!(selected_after(8, "中", drag((0, 0), (0, 0)), &sizes), [None, None]);
}

/// A selection that starts or ends in the blank end of a line stays there. On a narrower pane that place is
/// past the last column, never on the text before it.
#[test]
fn a_selection_in_the_blank_end_of_a_line_takes_no_text() {
    let text = "abcd\nxyz";
    let sizes = [(4, 6), (10, 6)];
    let seen = selected_after(10, text, drag((0, 6), (1, 1)), &sizes);
    assert_eq!(seen[0].as_ref().unwrap().0, "\nxy");
    assert_eq!(seen[1], Some(("\nxy".into(), (0, 6), (1, 1))));
    let seen = selected_after(10, text, drag((0, 5), (0, 8)), &sizes);
    assert_eq!(seen[0].as_ref().unwrap().0, "");
    assert_eq!(seen[1], Some((String::new(), (0, 5), (0, 8))));
    let seen = selected_after(10, text, Selection::block((0, 3), (1, 6)), &sizes);
    assert_eq!(seen[1], Some(("d".to_owned() + "\n", (0, 3), (1, 6))));
}

/// The prompt a shell draws again is cut at the new width. A selection that ends in the part that was cut
/// goes, for no other cell has that text.
#[test]
fn a_selection_in_the_cut_part_of_a_prompt_goes() {
    let text = "\x1b]133;A\x07$ \x1b]133;B\x07echo one two";
    let kept = selected_after(20, text, drag((0, 2), (0, 5)), &[(8, 6)]);
    assert_eq!(kept, [Some(("echo".into(), (0, 2), (0, 5)))]);
    assert_eq!(selected_after(20, text, drag((0, 7), (0, 13)), &[(8, 6)]), [None]);
}

/// A quick-select label copies its whole match, so it stays only while the screen shows all of it: neither
/// clipped at the new width nor with a row of it cut off.
#[test]
fn a_label_goes_when_part_of_its_text_is_cut() {
    let labels = |cols, text: &str, size: (u16, u16)| {
        let mut app = app();
        let pane = window_with(&mut app, cols, 6, text);
        let window = app.main_mut().unwrap();
        let mut mode = CopyModeState::new_at((0, 0));
        let hints = QuickSelectState::from_viewport(window.panes[&pane].parser.lock().grid(), 0);
        let count = hints.hints.len();
        mode.quick_select = Some(hints);
        window.copy_mode = Some(mode);
        resize(window, pane, size.0, size.1);
        let left = window.copy_mode.as_ref().and_then(|mode| mode.quick_select.as_ref());
        (count, left.map_or(0, |state| state.hints.len()))
    };
    let path = "/home/user/project/file.txt";
    let covering = format!("\x1b[?1049h{path}\n/tmp/ab");
    assert_eq!(labels(30, &covering, (10, 6)), (2, 1), "clipped at ten columns");
    assert_eq!(labels(30, &covering, (40, 3)), (2, 2));
    // The path wraps onto a second row, and the cursor is above it.
    let wrapped = format!("/tmp/ab\n{path}\x1b[H");
    assert_eq!(labels(20, &wrapped, (20, 2)), (2, 1), "its second row was cut");
    assert_eq!(labels(20, &wrapped, (9, 6)), (2, 2), "wrapped again, and all of it shown");
    // A prompt that the shell draws again is clipped on the primary screen too.
    let typed = format!("\x1b]133;A\x07$ \x1b]133;B\x07{path}");
    assert_eq!(labels(30, &typed, (10, 6)), (1, 0));
}
