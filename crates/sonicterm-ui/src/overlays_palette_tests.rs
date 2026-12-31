//! Contracts of the palette's geometry at every scale and window size.

use super::*;
use crate::command_label::CommandContext;
use crate::command_palette::{
    AgentRow, PaletteEntry, PickerKind, PickerRow, StatusSegmentRow, StatusSegmentRowKind,
    TabColorChoice,
};
use sonicterm_cfg::keymap::Action;

/// The extra inset the default configuration asks for.
const DEFAULT_PADDING: f32 = 2.0;

/// The scale factors the platforms report.
const SCALES: [f32; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 3.0];

/// An open command list with one recent command.
fn open_palette() -> CommandPalette {
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 1,
        pane_available: true,
        ..CommandContext::default()
    });
    palette.note_run(&PaletteEntry::Command(Action::NewTab));
    palette.open();
    palette
}

fn right(rect: Rect) -> f32 {
    rect.x + rect.w
}

fn bottom(rect: Rect) -> f32 {
    rect.y + rect.h
}

fn within(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && right(inner) <= right(outer)
        && bottom(inner) <= bottom(outer)
}

/// At scale 1 with the default padding, the panel, field, rows and headings have their design sizes.
#[test]
fn palette_uses_its_design_sizes_at_scale_one() {
    let mut palette = open_palette();
    let layout =
        PaletteLayout::compute(&mut palette, 1400.0, 1000.0, DEFAULT_PADDING, 1.0).unwrap();
    assert_eq!(layout.border.w, 620.0);
    assert_eq!(layout.border.h, PALETTE_MAX_HEIGHT);
    assert_eq!(layout.border.x, 390.0, "centered");
    assert_eq!(layout.query_row.x - layout.bg.x, 15.0);
    assert_eq!(layout.query_row.y - layout.bg.y, 15.0);
    assert_eq!(layout.query_row.h, 36.0);
    assert_eq!(layout.headings[0].line.h, 26.0);
    assert_eq!(layout.rows[0].line.h, 32.0);
    assert_eq!(layout.selected_row, Some(0));
    assert_eq!(layout.headings[0].label, "Recent");
    assert_eq!(bottom(layout.headings[0].line), layout.rows[0].line.y);
    assert_eq!(bottom(layout.bg) - bottom(layout.list), 15.0);
    let (list, query) = (layout.list, layout.query_row);
    assert_eq!((list.x, list.w), (query.x, query.w), "the rows are as wide as the field");
    assert_eq!(list.y - bottom(query), 8.0);
}

/// On a window with room, every size doubles from scale 1 to scale 2.
#[test]
fn palette_sizes_scale_together() {
    let mut palette = open_palette();
    let one = PaletteLayout::compute(&mut palette, 4000.0, 3000.0, DEFAULT_PADDING, 1.0).unwrap();
    let two = PaletteLayout::compute(&mut palette, 4000.0, 3000.0, DEFAULT_PADDING, 2.0).unwrap();
    assert_eq!((two.border.w, two.border.h), (one.border.w * 2.0, one.border.h * 2.0));
    assert_eq!(two.query_row.h, one.query_row.h * 2.0);
    assert_eq!(two.rows[0].line.h, one.rows[0].line.h * 2.0);
    assert_eq!(two.list.y - two.border.y, (one.list.y - one.border.y) * 2.0);
}

/// Rows and headings tile the list without gaps, every press area stays inside it, and the last
/// visible row can be cut by the list's edge while its text keeps its full line.
#[test]
fn rows_tile_the_list_and_press_areas_stay_inside_it() {
    for scale in SCALES {
        for window_h in [400.0, 700.0, 1300.0] {
            let mut palette = open_palette();
            let window_h = window_h * scale;
            let layout = PaletteLayout::compute(
                &mut palette,
                1400.0 * scale,
                window_h,
                DEFAULT_PADDING,
                scale,
            )
            .unwrap();
            assert!(within(layout.list, layout.bg));
            assert!(!layout.rows.is_empty(), "scale {scale} height {window_h}");
            let mut lines: Vec<Rect> = layout.headings.iter().map(|heading| heading.line).collect();
            lines.extend(layout.rows.iter().map(|row| row.line));
            lines.sort_by(|above, below| above.y.total_cmp(&below.y));
            for pair in lines.windows(2) {
                assert_eq!(bottom(pair[0]), pair[1].y, "scale {scale}");
            }
            for row in &layout.rows {
                assert!(within(row.rect, layout.list), "scale {scale}: {row:?}");
                assert!(within(row.rect, row.line));
            }
        }
    }
}

/// A list longer than the panel ends in a partly visible row at the design height.
#[test]
fn a_long_list_ends_with_a_partly_visible_row() {
    let mut palette = open_palette();
    let layout =
        PaletteLayout::compute(&mut palette, 1400.0, 1000.0, DEFAULT_PADDING, 1.0).unwrap();
    let last = layout.rows.last().unwrap();
    assert!(last.rect.h < last.line.h, "the last row is cut");
    assert_eq!(bottom(last.rect), bottom(layout.list));
}

/// The panel is only as tall as its content, and a list that fits never scrolls at any scale.
#[test]
fn a_short_list_makes_a_short_panel_that_does_not_scroll() {
    for scale in SCALES {
        let mut palette = open_palette();
        palette.set_query("quit");
        let count = palette.len();
        assert!((1..8).contains(&count), "test setup: a few matches");
        palette.move_selection_up();
        let layout = PaletteLayout::compute(
            &mut palette,
            2000.0 * scale,
            1500.0 * scale,
            DEFAULT_PADDING,
            scale,
        )
        .unwrap();
        assert!(layout.border.h < PALETTE_MAX_HEIGHT * scale);
        assert_eq!(palette.scroll_offset(), 0);
        assert_eq!(layout.rows.len(), count);
        assert!(layout.rows.iter().all(|row| row.rect.h >= row.line.h - 1.0), "scale {scale}");
    }
}

/// Narrow and short windows shrink the panel; nothing leaves the window or overlaps, and the
/// highlighted row is there, or the footer on a page without rows.
#[test]
fn small_windows_keep_the_panel_inside_and_its_parts_apart() {
    for scale in SCALES {
        for (window_w, window_h) in [(420.0, 700.0), (260.0, 260.0), (1200.0, 220.0)] {
            for rename in [false, true] {
                let mut palette = open_palette();
                if rename {
                    palette.start_rename_window("name");
                }
                let layout = PaletteLayout::compute(
                    &mut palette,
                    window_w,
                    window_h,
                    DEFAULT_PADDING,
                    scale,
                )
                .unwrap();
                assert!(right(layout.border) <= window_w && bottom(layout.border) <= window_h);
                assert!(layout.rows.iter().all(|row| within(row.rect, layout.list)));
                let selected = layout.selected_row.map(|index| layout.rows[index]);
                assert_eq!(selected.is_some(), !rename, "{window_w}x{window_h} at {scale}");
                assert!(selected.is_none_or(|row| row.rect.h >= row.line.h - 1.0));
                assert_eq!(layout.footer.is_some(), rename, "{window_w}x{window_h} at {scale}");
                if let Some(footer) = &layout.footer {
                    assert!(bottom(footer.rect) <= bottom(layout.bg));
                    assert!(layout.rows.iter().all(|row| bottom(row.rect) <= footer.rect.y));
                }
            }
        }
    }
}

/// A command that cannot run here shows why in place of its shortcut, which would do nothing; the
/// shortcut is back as soon as the command can run.
#[test]
fn a_disabled_command_shows_its_reason_instead_of_its_shortcut() {
    use sonicterm_cfg::keymap::{ActionWrapper, Binding, Keymap, Meta};
    let keymap = Keymap {
        meta: Meta { name: "row".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "ctrl+alt+c".into(),
            action: ActionWrapper(Action::CopyToClipboard),
        }],
    };
    let mut palette = open_palette();
    palette.set_keymap(&keymap, &crate::i18n::I18n::exactly("en"));
    palette.set_query("Copy to Clipboard");
    let hint = palette.shortcut_hint_for_visible_index(0).map(str::to_owned);
    assert!(hint.is_some(), "test setup: the command has a shortcut");
    let mut first_row = |selection_available| {
        palette.set_context(CommandContext {
            window_available: true,
            tab_count: 1,
            pane_available: true,
            selection_available,
            ..CommandContext::default()
        });
        let layout =
            PaletteLayout::compute(&mut palette, 1400.0, 1000.0, DEFAULT_PADDING, 1.0).unwrap();
        (layout.row_disabled[0], layout.row_shortcuts[0].clone(), layout.row_notes[0].clone())
    };
    assert_eq!(first_row(false), (true, None, Some("No text selected".into())));
    assert_eq!(first_row(true), (false, hint, None));
}

/// Opens one palette page.
type OpenPage = fn(&mut CommandPalette);

/// Every page the palette can show, by name, with content past one short window.
const PAGES: [(&str, OpenPage); 11] = [
    ("commands", |palette| palette.open()),
    ("query", |palette| {
        palette.open();
        palette.set_query("tab");
    }),
    ("no match", |palette| {
        palette.open();
        palette.set_query("no such command");
    }),
    ("tabs", |palette| {
        let mut tabs = crate::tabs::TabBar::new();
        for title in ["one", "two", "three"] {
            tabs.push(crate::tabs::Tab::new(title));
        }
        palette.set_tabs(&tabs, &crate::i18n::I18n::exactly("en"));
        palette.open_tabs();
    }),
    ("rename tab", |palette| palette.start_rename_tab("tab")),
    ("rename window", |palette| palette.start_rename_window("name")),
    ("tab color", |palette| {
        let choice = |name: &str| TabColorChoice { name: name.into(), hex: None };
        palette.start_tab_color_picker("tab", ["red", "green", "blue"].map(choice).to_vec());
    }),
    ("confirm", |palette| {
        let items = (0..6).map(|item| format!("item {item}")).collect();
        palette.start_confirm("title", "Apply", "Cancel", items);
    }),
    ("checklist", |palette| {
        let row = |kind, label: &str| StatusSegmentRow {
            kind,
            label: label.into(),
            note: String::new(),
            name: String::new(),
        };
        let rows = vec![
            row(StatusSegmentRowKind::Heading, "Core"),
            row(StatusSegmentRowKind::ShowStrip, "Show"),
            row(StatusSegmentRowKind::Heading, "More"),
            row(StatusSegmentRowKind::Reset, "Reset"),
        ];
        palette.start_status_segments("title", "keys", rows, None);
    }),
    ("picker", |palette| {
        let row = |index| PickerRow { value: format!("font {index}"), note: String::new() };
        let rows = (0..8).map(row).collect();
        palette.start_picker(PickerKind::FontFamily, "title", "keys", rows, "font 5");
    }),
    ("agents", |palette| {
        let row = |kind, label: &str| AgentRow { kind, label: label.into() };
        let rows = vec![
            row(AgentRowKind::Info, "Endpoint"),
            row(AgentRowKind::Session(9), "one"),
            row(AgentRowKind::Session(4), "two"),
            row(AgentRowKind::DisconnectAll, "Disconnect all"),
        ];
        palette.start_agents("title", "keys", rows);
    }),
];

/// Height of the smallest window that holds the query field and one row, in logical pixels.
const SMALLEST_PANEL: f32 = PALETTE_QUERY_HEIGHT + ROW_HEIGHT as f32 + 2.0 * PALETTE_BORDER;

/// Whatever the padding, scale and window size are, the panel and its parts stay inside the window
/// and apart, and the highlighted row is whole while the keyboard walks through the page, as long
/// as the window can hold the query field and one row. One palette goes through every page, so no
/// page depends on the height an earlier one published.
#[test]
fn every_window_that_holds_a_row_shows_the_highlighted_one() {
    let heights = [SMALLEST_PANEL, 80.0, 90.0, 104.0, 120.0, 140.0, 180.0, 220.0, 240.0, 330.0];
    let sizes = heights.into_iter().flat_map(|height| [(130.0, height), (420.0, height)]);
    for (width, height) in sizes.chain([(1200.0, 700.0)]) {
        for padding in [-4.0, 0.0, DEFAULT_PADDING, 16.0, 24.0, 40.0, 300.0, 1.0e30, f32::NAN] {
            for scale in SCALES {
                let mut palette = open_palette();
                let window =
                    Rect { x: 0.0, y: 0.0, w: (width * scale).ceil(), h: (height * scale).ceil() };
                for (page, open_page) in PAGES {
                    open_page(&mut palette);
                    for step in 0..palette.visible().len().clamp(4, 40) {
                        let case = format!(
                            "{page} step {step} in {width}x{height} at {scale}, padding {padding}"
                        );
                        let layout = PaletteLayout::compute(
                            &mut palette,
                            window.w,
                            window.h,
                            padding,
                            scale,
                        )
                        .unwrap();
                        assert!(within(layout.border, window), "{case}: {:?}", layout.border);
                        assert!(within(layout.query_row, layout.bg), "{case}: query");
                        assert!(within(layout.list, layout.bg), "{case}: list {:?}", layout.list);
                        assert!(layout.query_row.w >= 100.0 * scale, "{case}: query width");
                        assert!(bottom(layout.query_row) <= layout.list.y, "{case}");
                        assert!(layout.rows.iter().all(|row| within(row.rect, layout.list)));
                        if let Some(footer) = &layout.footer {
                            assert!(within(footer.rect, layout.bg), "{case}: footer");
                            assert!(bottom(layout.list) <= footer.rect.y, "{case}: footer");
                        }
                        if layout.empty_label.is_some() {
                            assert!(layout.list.h >= ROW_HEIGHT as f32 * scale - 1.0, "{case}");
                        }
                        if palette.selected() < palette.len() {
                            let row = layout.rows[layout.selected_row.expect(&case)];
                            assert_eq!(row.item_index, palette.selected(), "{case}");
                            assert!(row.rect.h >= row.line.h - 1.0, "{case}: {row:?}");
                        }
                        palette.move_selection_down();
                    }
                }
            }
        }
    }
}

/// Every configured padding, from none to more than any window holds.
const PADDINGS: [f32; 11] =
    [-4.0, 0.0, DEFAULT_PADDING, 16.0, 40.0, 80.0, 120.0, 300.0, 5000.0, f32::INFINITY, f32::NAN];

/// Rows stay wide enough for the start of a label and of the text beside it, whatever the padding
/// is: 160 logical pixels, and close to half of the panel, because a larger font comes with a wider
/// smallest window.
#[test]
fn no_padding_makes_the_rows_too_narrow_for_their_text() {
    for scale in SCALES {
        for width in [264.0, 300.0, 420.0, 540.0, 620.0, 1400.0] {
            for padding in PADDINGS {
                let mut palette = open_palette();
                let (window_w, window_h) = (width * scale, 700.0 * scale);
                let layout =
                    PaletteLayout::compute(&mut palette, window_w, window_h, padding, scale)
                        .unwrap();
                let case = format!("{width} wide at {scale}, padding {padding}");
                assert!(layout.border.x >= 0.0 && right(layout.border) <= window_w, "{case}");
                assert!(within(layout.list, layout.bg), "{case}");
                let least = (160.0 * scale).max(layout.border.w * 0.5 - 14.0 * scale) - 2.0;
                for row in &layout.rows {
                    assert!(row.rect.w >= least, "{case}: {} of {least}", row.rect.w);
                }
            }
        }
    }
}

/// A narrow window takes room from the side margin first, then from the side padding, and leaves
/// both alone while the rows are wide enough.
#[test]
fn a_narrow_window_gives_up_side_margin_then_side_padding() {
    let mut palette = open_palette();
    let mut sides = |width: f32, padding: f32| {
        let layout = PaletteLayout::compute(&mut palette, width, 700.0, padding, 1.0).unwrap();
        (layout.border.x, layout.query_row.x - layout.bg.x)
    };
    assert_eq!(sides(264.0, DEFAULT_PADDING), (24.0, 15.0), "both fit");
    let (margin, side_pad) = sides(264.0, 14.0);
    assert!(margin < 24.0, "the margin gives way: {margin}");
    assert_eq!(side_pad, 27.0, "the padding does not yet");
    let (margin, side_pad) = sides(264.0, 40.0);
    assert_eq!(margin, 0.0);
    assert!(side_pad > 15.0 && side_pad < 53.0, "then the padding does: {side_pad}");
    assert_eq!(sides(1400.0, 40.0).1, 53.0, "a wide window keeps the configured padding");
}

/// A short window takes room from the outer margin first, then from the padding, then from the
/// footer, and never from the last row.
#[test]
fn a_short_window_gives_up_margin_then_padding_then_the_footer() {
    let mut palette = open_palette();
    PAGES.iter().find(|(page, _)| *page == "picker").unwrap().1(&mut palette);
    let mut layout_at = |height: f32| {
        PaletteLayout::compute(&mut palette, 420.0, height, DEFAULT_PADDING, 1.0).unwrap()
    };
    let padding = |layout: &PaletteLayout| layout.query_row.y - layout.bg.y;

    let roomy = layout_at(330.0);
    assert!(roomy.border.h <= 330.0 - 96.0, "the margin is kept");
    assert_eq!(padding(&roomy), 15.0);

    // The panel needs 135: two borders, the padding, the field, a gap, a row, a gap, the footer.
    let no_margin = layout_at(135.0);
    assert_eq!((no_margin.border.y, no_margin.border.h), (0.0, 135.0));
    assert_eq!(padding(&no_margin), 15.0);
    assert!(no_margin.footer.is_some());

    let tight = layout_at(110.0);
    assert!(padding(&tight) < 15.0 && tight.footer.is_some());
    assert_eq!(tight.list.h, 32.0);

    let no_footer = layout_at(100.0);
    assert!(no_footer.footer.is_none());
    assert_eq!(no_footer.rows[no_footer.selected_row.unwrap()].rect.h, 32.0);
}

/// Rename pages list nothing, so their footer, with its keys or the refusal, stays in every window
/// that holds it below the query field.
#[test]
fn a_short_window_keeps_a_rename_pages_footer() {
    let mut palette = open_palette();
    palette.start_rename_window("name");
    palette.input_window_name("line\nbreak");
    for scale in SCALES {
        let height = 72.0 * scale + 4.0;
        let layout = PaletteLayout::compute(&mut palette, 420.0 * scale, height, 40.0, scale);
        let footer = layout.unwrap().footer.expect("the refusal is shown");
        assert!(footer.is_error);
        assert_eq!(footer.rect.h, (PALETTE_FOOTER_HEIGHT * scale).round());
    }
}

/// The plain command and tab lists have no footer; every mode with its own keys or limits has one,
/// and a refused window name shows the reason there.
#[test]
fn only_modes_with_keys_or_limits_have_a_footer() {
    let mut palette = open_palette();
    let footer = |palette: &mut CommandPalette| {
        let refused = palette.window_name_error().is_some();
        let layout = PaletteLayout::compute(palette, 1400.0, 1000.0, DEFAULT_PADDING, 1.0).unwrap();
        layout.footer.map(|footer| {
            assert_eq!(footer.is_error, refused, "only a refusal is drawn as one");
            footer.label
        })
    };
    assert_eq!(footer(&mut palette), None);
    palette.open_tabs();
    assert_eq!(footer(&mut palette), None);
    palette.start_rename_tab("tab");
    assert_eq!(footer(&mut palette).unwrap(), palette.text().rename_footer);
    palette.start_rename_window("name");
    assert_eq!(footer(&mut palette).unwrap(), palette.text().window_name_footer);
    palette.input_window_name("line\nbreak");
    assert_eq!(footer(&mut palette).unwrap(), palette.text().window_name_controls);
    palette.start_tab_color_picker("tab", Vec::new());
    assert_eq!(footer(&mut palette).unwrap(), palette.text().color_footer);
    palette.start_picker(
        crate::command_palette::PickerKind::Theme,
        "title",
        "picker keys",
        Vec::new(),
        "",
    );
    assert_eq!(footer(&mut palette).unwrap(), "picker keys");
}

/// The checklist's own headings are drawn as headings, so no press area covers one, and its rows
/// keep their filtered indices.
#[test]
fn checklist_headings_are_not_rows() {
    let row = |kind, label: &str| StatusSegmentRow {
        kind,
        label: label.to_owned(),
        note: String::new(),
        name: String::new(),
    };
    let mut palette = CommandPalette::new();
    palette.start_status_segments(
        "title",
        "keys",
        vec![
            row(StatusSegmentRowKind::ShowStrip, "Show"),
            row(StatusSegmentRowKind::Heading, "Core"),
            row(StatusSegmentRowKind::Reset, "Reset"),
        ],
        None,
    );
    let layout =
        PaletteLayout::compute(&mut palette, 1400.0, 1000.0, DEFAULT_PADDING, 1.0).unwrap();
    assert_eq!(layout.headings.len(), 1);
    assert_eq!(layout.headings[0].label, "Core");
    let items: Vec<usize> = layout.rows.iter().map(|row| row.item_index).collect();
    assert_eq!(items, [0, 2]);
    assert_eq!(layout.row_labels, ["Show", "Reset"]);
}

/// Scrolling to the last command brings it whole to the list's bottom edge and cuts the top line.
#[test]
fn the_last_row_rests_on_the_lists_bottom_edge() {
    for scale in SCALES {
        let mut palette = open_palette();
        let compute = |palette: &mut CommandPalette| {
            PaletteLayout::compute(palette, 1400.0 * scale, 1000.0 * scale, DEFAULT_PADDING, scale)
                .unwrap()
        };
        let _ = compute(&mut palette);
        palette.move_selection_up();
        let layout = compute(&mut palette);
        let last = layout.rows.last().unwrap();
        assert_eq!(last.item_index, palette.len() - 1);
        assert_eq!(layout.selected_row, Some(layout.rows.len() - 1));
        assert!((bottom(last.line) - bottom(layout.list)).abs() <= scale + 1.0, "scale {scale}");
    }
}

/// A long line splits after a space when there is one late enough, between graphemes otherwise, and
/// never loses text or splits a combined character.
#[test]
fn long_lines_split_at_spaces_or_graphemes_without_losing_text() {
    let ten = |text: &str| -> Vec<(usize, f32)> {
        text.char_indices().map(|(start, _)| (start, 10.0)).collect()
    };
    let words = "allow the program to read";
    assert_eq!(split_line(words, &ten(words), 130.0), ("allow the", "program to read"));
    assert_eq!(split_line(words, &ten(words), 1000.0), (words, ""));
    let chinese = "请在其中为以下项目选择";
    assert_eq!(split_line(chinese, &ten(chinese), 45.0), ("请在其中", "为以下项目选择"));
    let accents = "e\u{301}e\u{301}";
    let advances = [(0, 10.0), (3, 10.0)];
    assert_eq!(split_line(accents, &advances, 15.0), ("e\u{301}", "e\u{301}"));
    assert_eq!(split_line("wide", &ten("wide"), 5.0), ("wide", ""), "too narrow to split");
}
