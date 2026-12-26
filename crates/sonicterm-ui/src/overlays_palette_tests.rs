//! Contracts of the palette's geometry at every scale and window size.

use super::*;
use crate::command_label::CommandContext;
use crate::command_palette::{PaletteEntry, StatusSegmentRow, StatusSegmentRowKind};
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
    assert_eq!(layout.query_row.x - layout.bg.x, 18.0);
    assert_eq!(layout.query_row.y - layout.bg.y, 18.0);
    assert_eq!(layout.query_row.h, 36.0);
    assert_eq!(layout.headings[0].line.h, 26.0);
    assert_eq!(layout.rows[0].line.h, 32.0);
    assert_eq!(layout.selected_row, Some(0));
    assert_eq!(layout.headings[0].label, "Recent");
    assert_eq!(bottom(layout.headings[0].line), layout.rows[0].line.y);
    assert_eq!(bottom(layout.bg) - bottom(layout.list), 18.0);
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

/// Narrow and short windows shrink the panel; nothing leaves the window or overlaps.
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
                assert!(layout.border.w <= window_w && layout.border.h <= window_h);
                assert!(right(layout.border) <= window_w && bottom(layout.border) <= window_h);
                assert!(layout.list.h >= 0.0 && layout.list.w >= 0.0);
                assert!(layout.rows.iter().all(|row| within(row.rect, layout.list)));
                if let Some(footer) = &layout.footer {
                    assert!(bottom(footer.rect) <= bottom(layout.bg));
                    assert!(layout.rows.iter().all(|row| bottom(row.rect) <= footer.rect.y));
                }
            }
        }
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
