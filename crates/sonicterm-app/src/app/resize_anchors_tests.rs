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
    // On a pane that shows all of its text, there is no history to look at.
    resize(window, pane, 40, 20);
    assert_eq!(top(window), None);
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
