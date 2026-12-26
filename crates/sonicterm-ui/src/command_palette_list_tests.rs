//! Contracts of the palette's list: recent commands, headings, scrolling and trackpad travel.

use super::*;
use crate::i18n::test_translator as translator;
use PaletteEntry::Command;

/// Everything a window with tabs, a pane and a selection allows.
fn full_context() -> CommandContext {
    CommandContext {
        window_available: true,
        tab_count: 2,
        pane_available: true,
        selection_available: true,
        ..CommandContext::default()
    }
}

/// An open command list in a window that allows everything.
fn open_palette() -> CommandPalette {
    let mut palette = CommandPalette::new();
    palette.set_context(full_context());
    palette.open();
    palette
}

/// The lines of the list as text: headings in brackets, rows by label.
fn lines(palette: &CommandPalette) -> Vec<String> {
    palette
        .lines()
        .map(|line| match line.kind {
            ListLineKind::Heading(label) => format!("[{label}]"),
            ListLineKind::Row(index) => {
                palette.label_for_visible_index(index).unwrap_or_default().to_owned()
            }
        })
        .collect()
}

/// The labels of the Recent rows, in order.
fn recent_labels(palette: &CommandPalette) -> Vec<String> {
    (0..palette.len())
        .filter(|&index| palette.is_recent_row(index))
        .map(|index| palette.label_for_visible_index(index).unwrap().to_owned())
        .collect()
}

/// The empty command list opens with the recent commands, newest first, and still lists each of
/// them in its own group; the group is hidden until something has run.
#[test]
fn recent_commands_lead_the_empty_list_and_stay_in_their_groups() {
    let mut palette = open_palette();
    assert_eq!(lines(&palette)[..2], ["[Tabs]", "New Tab"], "nothing has run yet");
    let grouped = palette.len();
    palette.note_run(&Command(Action::NewTab));
    palette.note_run(&Command(Action::SplitRight));
    palette.close();
    palette.open();
    assert_eq!(
        lines(&palette)[..5],
        ["[Recent]", "Split Pane Right", "New Tab", "[Tabs]", "New Tab"]
    );
    assert_eq!(palette.len(), grouped + 2);
    assert_eq!(palette.selected(), 0, "the first recent command is highlighted");
    assert_eq!(palette.current(), Some(&Command(Action::SplitRight)));
}

/// Recent keeps the five newest commands, moves a repeated one to the top, keeps About, and never
/// remembers a tab target.
#[test]
fn recent_commands_are_bounded_distinct_and_never_tabs() {
    let mut palette = open_palette();
    for action in [
        Action::NewTab,
        Action::SplitRight,
        Action::SplitDown,
        Action::ClosePane,
        Action::NewWindow,
        Action::OpenSearch,
        Action::SplitDown,
    ] {
        palette.note_run(&Command(action));
    }
    palette.note_run(&PaletteEntry::About);
    let mut tabs = TabBar::new();
    let id = tabs.push(Tab::new("work"));
    palette.note_run(&PaletteEntry::Tab { id, title: "work".into(), position: 0 });
    palette.open();
    let labels = recent_labels(&palette);
    assert_eq!(labels.len(), MAX_RECENT_COMMANDS);
    assert_eq!(labels[0], "About SonicTerm");
    assert_eq!(labels[1], crate::command_label::label(&Action::SplitDown));
    assert_eq!(labels[4], crate::command_label::label(&Action::ClosePane));
}

/// A recent command that cannot run in this window is left out, comes back when it can, and leaves
/// the highlight on the same command either way.
#[test]
fn recent_commands_follow_what_the_window_allows() {
    let mut palette = open_palette();
    palette.note_run(&Command(Action::NewTab));
    palette.note_run(&Command(Action::CopyToClipboard));
    palette.open();
    assert_eq!(recent_labels(&palette).len(), 2);
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
    palette.set_context(CommandContext { selection_available: false, ..full_context() });
    assert_eq!(recent_labels(&palette), ["New Tab"]);
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
    assert!(!palette.is_recent_row(palette.selected()), "its group's row holds the highlight");
    palette.set_context(full_context());
    assert_eq!(recent_labels(&palette).len(), 2);
    assert_eq!(palette.highlighted(), Some(&Command(Action::CopyToClipboard)));
}

/// A typed query and the tab list are flat: no headings, no Recent copies, no entry twice.
#[test]
fn queries_and_the_tab_list_are_flat_without_duplicates() {
    let mut palette = open_palette();
    palette.note_run(&Command(Action::NewTab));
    palette.open();
    palette.set_query("tab");
    assert!(palette.lines().all(|line| matches!(line.kind, ListLineKind::Row(_))));
    let new_tabs =
        palette.visible().iter().filter(|entry| ***entry == Command(Action::NewTab)).count();
    assert_eq!(new_tabs, 1);
    let mut tabs = TabBar::new();
    tabs.push(Tab::new("one"));
    palette.set_tabs(&tabs, &translator("en"));
    palette.open_tabs();
    assert_eq!(lines(&palette), ["Go to Tab 1: one"]);
}

/// The painted-frame identity changes when only the order of the recent commands changes, which
/// keeps the row count, the query and the highlight index.
#[test]
fn presentation_hash_tracks_the_recent_order() {
    let mut palette = open_palette();
    palette.note_run(&Command(Action::NewTab));
    palette.note_run(&Command(Action::SplitRight));
    palette.open();
    let (before, count) = (palette.presentation_hash(), palette.len());
    palette.note_run(&Command(Action::NewTab));
    palette.open();
    assert_eq!(palette.len(), count);
    assert_ne!(palette.presentation_hash(), before);
}

/// Two confirmation pages with the same number of rows still paint as different frames.
#[test]
fn presentation_hash_tracks_a_confirmation_pages_text() {
    let mut palette = CommandPalette::new();
    palette.start_confirm("First?", "Apply", "Cancel", vec!["one".into()]);
    let first = palette.presentation_hash();
    palette.start_confirm("Second?", "Apply", "Cancel", vec!["one".into()]);
    assert_ne!(palette.presentation_hash(), first);
}

/// Arrow keys visit every row and no heading, each shown whole, and a row that opens a group shows
/// its heading too when it is reached from below.
#[test]
fn arrow_keys_show_whole_rows_and_the_heading_of_a_first_row() {
    let mut palette = open_palette();
    palette.note_run(&Command(Action::NewTab));
    palette.open();
    palette.set_list_height(3 * ROW_HEIGHT + 10);
    let span = |palette: &CommandPalette| {
        palette
            .lines()
            .find(|line| line.kind == ListLineKind::Row(palette.selected()))
            .map(|line| (line.top, line.top + line.height))
            .unwrap()
    };
    for down in [true, false] {
        for _ in 0..palette.len() {
            if down {
                palette.move_selection_down();
            } else {
                palette.move_selection_up();
            }
            let (top, bottom) = span(&palette);
            assert!(top >= palette.scroll_offset());
            assert!(bottom <= palette.scroll_offset() + palette.list_height());
        }
    }
    assert_eq!(palette.selected(), 0);
    assert_eq!(palette.scroll_offset(), 0, "the first heading is back in view");
}

/// A page step moves by the whole rows that fit, stops at both ends, and lands on rows only.
#[test]
fn page_steps_move_by_the_visible_rows_and_stop_at_the_ends() {
    let mut palette = open_palette();
    palette.set_list_height(4 * ROW_HEIGHT + 9);
    assert!(palette.step_page(true));
    assert_eq!(palette.selected(), 4);
    assert!(palette.step_page(false));
    assert!(palette.step_page(false));
    assert_eq!(palette.selected(), 0);
    for _ in 0..palette.len() {
        palette.step_page(true);
    }
    assert_eq!(palette.selected(), palette.len() - 1);
    palette.start_rename_tab("title");
    assert!(!palette.step_page(true), "a name editor has no rows to page");
}

/// Selecting in place highlights a row at the edge without scrolling, and an unchanged list height
/// keeps it there, so the release finds the row the press found.
#[test]
fn a_press_on_an_edge_row_does_not_move_the_list() {
    let mut palette = open_palette();
    let height = 2 * ROW_HEIGHT + 20;
    palette.set_list_height(height);
    assert!(palette.select_in_place(|palette| palette.select_visible_index(2)));
    assert_eq!((palette.selected(), palette.scroll_offset()), (2, 0));
    palette.set_list_height(height);
    assert_eq!(palette.scroll_offset(), 0);
    palette.move_selection_down();
    assert!(palette.scroll_offset() > 0, "a key press brings the highlight into view again");
}

/// Trackpad travel adds up to whole rows and keeps the rest, in the direction the fingers move.
#[test]
fn trackpad_travel_accumulates_to_whole_rows() {
    let mut palette = open_palette();
    assert_eq!(palette.wheel_travel(-0.4), 0);
    assert_eq!(palette.wheel_travel(-0.4), 0);
    assert_eq!(palette.wheel_travel(-0.4), 1);
    assert_eq!(palette.wheel_travel(-2.9), 3, "the kept 0.2 row counts");
    assert_eq!(palette.wheel_travel(f64::NAN), 0);
    let rows = palette.len() as isize;
    assert_eq!(palette.wheel_travel(-f64::MAX), rows, "one event is bounded by the list");
}

/// Travel is dropped when the fingers reverse, when the gesture ends, and on another page.
#[test]
fn trackpad_travel_resets_on_reversal_end_and_page_change() {
    let mut palette = open_palette();
    palette.wheel_travel(-0.9);
    assert_eq!(palette.wheel_travel(0.5), 0);
    assert_eq!(palette.wheel_travel(0.5), -1, "only the new direction counts");
    palette.wheel_travel(-0.9);
    palette.end_wheel_travel();
    assert_eq!(palette.wheel_travel(-0.5), 0);
    palette.open();
    assert_eq!(palette.wheel_travel(-0.5), 0, "a reopened list starts from rest");
}

/// A tab whose title was renamed shows its folder at the right; one that shows its folder already
/// has no note, and a changed folder repaints.
#[test]
fn a_renamed_tab_keeps_its_folder_as_a_note() {
    let i18n = translator("en");
    let mut tabs = TabBar::new();
    let id = tabs.push(Tab::new("#1 \u{f115} src/sonicterm"));
    let mut palette = CommandPalette::new();
    palette.set_context(full_context());
    palette.set_tabs(&tabs, &i18n);
    palette.open_tabs();
    assert_eq!(palette.note_for_visible_index(0), None);
    tabs.set_custom_title(id, "deploy".to_owned());
    palette.set_tabs(&tabs, &i18n);
    assert_eq!(palette.note_for_visible_index(0), Some("src/sonicterm"));
    let before = palette.presentation_hash();
    palette.set_keymap(&Keymap::default(), &i18n);
    palette.set_locale(&i18n);
    assert_eq!(palette.note_for_visible_index(0), Some("src/sonicterm"), "refreshes keep it");
    tabs.set_title(id, "#1 \u{f115} src/other");
    palette.set_tabs(&tabs, &i18n);
    assert_eq!(palette.note_for_visible_index(0), Some("src/other"));
    assert_ne!(palette.presentation_hash(), before);
}
