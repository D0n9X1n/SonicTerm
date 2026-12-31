//! The painter keeps every glyph inside its part of the palette, on instances and on pixels.

use super::*;
use sonicterm_render_model::boundary::cfg::keymap::Action;
use sonicterm_render_model::boundary::ui::command_label::CommandContext;
use sonicterm_render_model::boundary::ui::command_palette::PaletteEntry;

/// The palette's fonts at one scale factor.
struct Fonts {
    body: sonicterm_engine::FontStack,
    small: sonicterm_engine::FontStack,
    /// Logical size of the terminal font; the small text is one smaller.
    size: f32,
    scale: f32,
}

impl Fonts {
    /// Fonts for a 13 px terminal font.
    fn tracked(scale: f32) -> Self {
        Self::sized(13.0, scale)
    }

    fn sized(size: f32, scale: f32) -> Self {
        let body = crate::lib_tests::tracked_font_stack(f64::from(size * scale));
        let small = body.with_font_size(f64::from((size - 1.0) * scale));
        Self { body, small, size, scale }
    }

    fn palette(&self) -> PaletteFonts<'_> {
        PaletteFonts {
            body: &self.body,
            body_px: self.size * self.scale,
            small: &self.small,
            small_px: (self.size - 1.0) * self.scale,
        }
    }
}

/// One palette painted into instances, with what the painter was given.
struct Painted {
    layout: PaletteLayout,
    colors: PaletteColors,
    atlas: GlyphAtlas,
    quads: Vec<QuadInstance>,
    glyphs: Vec<GlyphInstance>,
    field: Option<FieldGeometry>,
    surface: (f32, f32),
}

/// Lay out and paint `palette` for a window of `surface` physical pixels, as the renderer does with
/// the default panel padding.
fn paint(
    palette: &mut CommandPalette,
    theme: &Theme,
    fonts: &Fonts,
    surface: (f32, f32),
) -> Painted {
    paint_padded(palette, theme, fonts, surface, 2.0)
}

/// [`paint`] with a configured `panel_padding`.
fn paint_padded(
    palette: &mut CommandPalette,
    theme: &Theme,
    fonts: &Fonts,
    surface: (f32, f32),
    panel_padding: f32,
) -> Painted {
    let text = FieldText::palette(palette, "");
    let layout = PaletteLayout::compute(palette, surface.0, surface.1, panel_padding, fonts.scale)
        .expect("open");
    let colors = PaletteColors::from_theme(theme);
    let (mut quads, mut glyphs) = (Vec::new(), Vec::new());
    let mut atlas = GlyphAtlas::new(1024, 1024);
    let cursor = hex_to_premultiplied_rgba(&theme.colors.cursor.0, 1.0);
    let cursor_text = hex_to_premultiplied_rgba(&theme.colors.cursor_text.0, 1.0);
    let mut painter = PalettePainter {
        layout: &layout,
        colors,
        scrim: [0.0, 0.0, 0.0, 0.28],
        scale: fonts.scale,
        surface,
        atlas: &mut atlas,
        quads: &mut quads,
        glyphs: &mut glyphs,
    };
    painter.paint_boxes();
    let style = QueryStyle {
        selection: field_selection_colors(theme),
        caret: (cursor, cursor_text),
        caret_fallback_w: 6.0 * fonts.scale,
        environment: 7,
        presented: None,
    };
    let field = painter.paint_query(fonts.palette(), text.as_ref(), style);
    painter.paint_lines(fonts.palette(), palette.mode());
    Painted { layout, colors, atlas, quads, glyphs, field, surface }
}

/// An open command list in a window that has a tab and a pane but no selection.
fn open_palette() -> CommandPalette {
    let mut palette = CommandPalette::new();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 1,
        pane_available: true,
        ..CommandContext::default()
    });
    for action in [Action::NewTab, Action::SplitRight, Action::OpenSearch] {
        palette.note_run(&PaletteEntry::Command(action));
    }
    palette.open();
    palette
}

impl Painted {
    /// Paint the boxes and rows again after a test changed the layout.
    fn repaint(&mut self, theme: &Theme, fonts: &Fonts) {
        self.quads.clear();
        self.glyphs.clear();
        let mut painter = PalettePainter {
            layout: &self.layout,
            colors: PaletteColors::from_theme(theme),
            scrim: [0.0, 0.0, 0.0, 0.28],
            scale: fonts.scale,
            surface: self.surface,
            atlas: &mut self.atlas,
            quads: &mut self.quads,
            glyphs: &mut self.glyphs,
        };
        painter.paint_boxes();
        painter.paint_lines(fonts.palette(), CommandPaletteMode::Commands);
    }

    /// The part of the frame the software presenter shows, over `background`.
    fn software(&self, background: ThemeRgb) -> crate::software_frame::SoftwareFrame {
        let (width, height) = (self.surface.0 as u32, self.surface.1 as u32);
        let clear = background.to_rgba_f32_linear(1.0);
        let mut frame = crate::software_frame::SoftwareFrame::new(width, height, clear).unwrap();
        let images = GlyphAtlas::new(1, 1);
        frame.draw_layers(&self.atlas, &images, &[], &[], &[], &self.quads, &self.glyphs);
        frame
    }

    /// The same frame through the wgpu pipeline, as tightly packed BGRA pixels.
    fn hardware(&mut self, background: ThemeRgb) -> Vec<[u8; 4]> {
        use crate::core::core_tests::RetainedPixelFixture;
        let (width, height) = (self.surface.0 as u32, self.surface.1 as u32);
        let mut fixture = RetainedPixelFixture::sized(width, height);
        fixture.upload_glyphs(&mut self.atlas);
        let [red, green, blue, alpha] = background.to_rgba_f32_linear(1.0).map(f64::from);
        fixture.draw_glyphs(
            true,
            PixelRect { x: 0, y: 0, w: width, h: height },
            wgpu::Color { r: red, g: green, b: blue, a: alpha },
            &self.quads,
            &self.glyphs,
        );
        read_back(&fixture.device, &fixture.queue, &fixture.target, width, height)
    }
}

/// Copy a BGRA target into rows of `width` pixels.
fn read_back(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Vec<[u8; 4]> {
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("palette readback"),
        size: u64::from(stride) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).expect("palette readback poll");
    let mapped = slice.get_mapped_range().expect("mapped palette pixels");
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for row in mapped.chunks(stride as usize) {
        pixels.extend(row[..width as usize * 4].as_chunks::<4>().0.iter().copied());
    }
    pixels
}
/// A glyph's `(left, top, right, bottom)` in surface pixels.
fn edges(glyph: &GlyphInstance, surface: (f32, f32)) -> (f32, f32, f32, f32) {
    let (left, top, width, height) = crate::cursor::ndc_rect_px(glyph.rect, surface.0, surface.1);
    (left, top, left + width, top + height)
}

impl Painted {
    /// The edges of the glyphs whose center lies in `area`.
    fn glyphs_in(&self, area: Rect) -> Vec<(f32, f32, f32, f32)> {
        self.glyphs
            .iter()
            .map(|glyph| edges(glyph, self.surface))
            .filter(|(left, top, right, bottom)| {
                area.contains((left + right) * 0.5, (top + bottom) * 0.5)
            })
            .collect()
    }
}

/// Largest gap between neighboring glyphs of one line, as `(end of the left part, start of the
/// right part)`: where a row's label ends and its right-hand text begins.
fn widest_gap(mut glyphs: Vec<(f32, f32, f32, f32)>) -> (f32, f32) {
    glyphs.sort_by(|left, right| left.0.total_cmp(&right.0));
    glyphs
        .windows(2)
        .map(|pair| (pair[0].2, pair[1].0))
        .max_by(|first, second| (first.1 - first.0).total_cmp(&(second.1 - second.0)))
        .expect("at least two glyphs")
}

/// The mark, the query and `Esc` never overlap; a field too narrow for all of them drops `Esc`, then
/// the mark, and gives the query everything that is left.
#[test]
fn query_sides_never_overlap_and_give_way_to_the_query() {
    let field = |width: f32| Rect { x: 10.0, y: 0.0, w: width, h: 36.0 };
    let wide = query_sides(field(400.0), Some(9.0), 22.0, 52.0, 1.0);
    assert!(wide.mark_x.unwrap() + 9.0 < wide.text.x);
    assert!(wide.text.right() < wide.escape_x.unwrap());
    let no_escape = query_sides(field(110.0), Some(9.0), 22.0, 52.0, 1.0);
    assert!(no_escape.mark_x.is_some() && no_escape.escape_x.is_none());
    let narrow = query_sides(field(70.0), Some(9.0), 22.0, 52.0, 1.0);
    assert_eq!((narrow.mark_x, narrow.escape_x), (None, None));
    assert_eq!((narrow.text.x, narrow.text.w), (20.0, 50.0));
    assert_eq!(query_sides(field(4.0), Some(9.0), 22.0, 52.0, 1.0).text.w, 0.0);
}

/// A long query scrolls inside its own area: no glyph, highlight or caret reaches the mark or `Esc`,
/// and the caret at the end stays visible.
#[test]
fn a_long_query_scrolls_between_the_mark_and_escape() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    for scale in [1.0, 1.5, 2.0] {
        let mut palette = open_palette();
        palette.set_query("a query far longer than the field ".repeat(5));
        palette.select_all();
        let surface = (900.0 * scale, 700.0 * scale);
        let painted = paint(&mut palette, &Theme::default(), &Fonts::tracked(scale), surface);
        let field = painted.field.expect("an editable field presents its geometry");
        let text = field.placement.clip;
        let row = painted.layout.query_row;
        assert!(text.x > row.x + 12.0 * scale && text.right() < row.x + row.w - 12.0 * scale);
        assert!(field.caret.x >= text.x && field.caret.right() <= text.right());
        assert!(field.caret.w > 0.0);
        let highlight = field.selection.expect("the selection is shown");
        assert!(highlight.x >= text.x && highlight.right() <= text.right());
        let mut inside = 0;
        for (left, _, right, _) in painted.glyphs_in(row) {
            let beside = right <= text.x || left >= text.right();
            let within = left >= text.x - 0.5 && right <= text.right() + 0.5;
            assert!(beside || within, "scale {scale}: a glyph spans {left}..{right}");
            inside += usize::from(within);
        }
        assert!(inside > 20, "the query is drawn");
    }
}

/// An empty query shows its placeholder beside a slim caret, which covers none of its characters.
#[test]
fn an_empty_query_keeps_its_placeholder_clear_of_the_caret() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let fonts = Fonts::tracked(2.0);
    let painted = paint(&mut open_palette(), &Theme::default(), &fonts, (1800.0, 1400.0));
    let field = painted.field.unwrap();
    assert_eq!(field.caret.w, 4.0);
    let text = field.placement.clip;
    let area = Rect { x: text.x, y: text.y, w: text.w, h: text.h };
    let glyphs = painted.glyphs_in(area);
    assert!(glyphs.len() > 8, "the placeholder is drawn");
    assert!(glyphs.iter().all(|(left, ..)| *left >= field.caret.right()));
}

/// Everything below the field stays inside its own box at every scroll position and scale: rows and
/// headings in the list, the footer in the footer.
#[test]
fn list_text_never_leaves_the_list() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    for scale in [1.0, 1.25, 2.0] {
        let fonts = Fonts::tracked(scale);
        let surface = (900.0 * scale, 700.0 * scale);
        let mut palette = open_palette();
        for _ in 0..4 {
            let painted = paint(&mut palette, &Theme::default(), &fonts, surface);
            let (list, field) = (painted.layout.list, painted.layout.query_row);
            let mut in_list = 0;
            for glyph in &painted.glyphs {
                let (left, top, right, bottom) = edges(glyph, surface);
                if bottom <= field.y + field.h {
                    // When: bottom is above the field's end, the glyph belongs to the query field.
                    continue;
                }
                in_list += 1;
                assert!(top >= list.y - 0.5 && bottom <= list.y + list.h + 0.5, "scale {scale}");
                assert!(left >= list.x && right <= list.x + list.w, "scale {scale}");
            }
            assert!(in_list > 50);
            palette.step_page(true);
            palette.move_selection_down();
        }
    }
}

/// The palette with Copy to Clipboard found by name and bound to a shortcut. It cannot run without a
/// selection.
fn copy_command(selection_available: bool) -> CommandPalette {
    use sonicterm_render_model::boundary::cfg::keymap::{ActionWrapper, Binding, Keymap, Meta};
    let keymap = Keymap {
        meta: Meta { name: "row".into(), version: "1.0".into() },
        bindings: vec![Binding {
            keys: "ctrl+alt+c".into(),
            action: ActionWrapper(Action::CopyToClipboard),
        }],
    };
    let i18n = sonicterm_render_model::boundary::ui::i18n::I18n::exactly("en");
    let mut palette = open_palette();
    palette.set_context(CommandContext {
        window_available: true,
        tab_count: 1,
        pane_available: true,
        selection_available,
        ..CommandContext::default()
    });
    palette.set_keymap(&keymap, &i18n);
    palette.set_query("Copy to Clipboard");
    palette
}

/// The glyphs of the first row's label and of its right-hand text, after checking that both stay
/// inside the row and apart. The parts are told apart by the widest gap, so the font must be small
/// enough for a space between words to be narrower than the gap between columns.
fn row_parts(painted: &Painted) -> (usize, usize) {
    let row = painted.layout.rows[0].line;
    let glyphs = painted.glyphs_in(row);
    let inner = (row.x + PALETTE_ROW_PAD_X, row.x + row.w - PALETTE_ROW_PAD_X);
    assert!(glyphs.iter().all(|glyph| glyph.0 >= inner.0 - 1.0 && glyph.2 <= inner.1 + 1.0));
    let (label_end, right_start) = widest_gap(glyphs.clone());
    assert!(right_start - label_end >= PALETTE_ROW_COLUMN_GAP - 3.0, "the parts are apart");
    let label = glyphs.iter().filter(|glyph| glyph.0 < right_start).count();
    (label, glyphs.len() - label)
}

/// The selected row shows an accent bar inside its left end and an accent label right of the bar;
/// other rows keep the label color, and a selected command that cannot run stays dim.
#[test]
fn the_selected_row_shows_an_accent_bar_and_label() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let theme = Theme::default();
    let ink_of = |color| crate::color::chrome_color_to_linear_rgba(ink(color));
    // The glyphs of the row at `index` in its left third, where only the label is.
    let label = |painted: &Painted, index: usize| -> Vec<((f32, f32, f32, f32), [f32; 4])> {
        let line = painted.layout.rows[index].line;
        let placed =
            painted.glyphs.iter().map(|glyph| (edges(glyph, painted.surface), glyph.color));
        placed
            .filter(|(edges, _)| {
                edges.0 < line.x + line.w / 3.0 && edges.1 >= line.y && edges.3 <= line.y + line.h
            })
            .collect()
    };
    for scale in [1.0, 2.0] {
        let surface = (900.0 * scale, 700.0 * scale);
        let painted = paint(&mut open_palette(), &theme, &Fonts::tracked(scale), surface);
        let accent = painted.colors.accent.to_rgba_f32_linear(1.0);
        let selected = painted.layout.selected_row.expect("a selected row");
        let row = painted.layout.rows[selected].rect;
        let (bar_w, inset) = (PALETTE_ROW_BAR_W * scale, PALETTE_ROW_BAR_INSET * scale);
        let bar = px_to_ndc(row.x, row.y + inset, bar_w, row.h - inset * 2.0, surface.0, surface.1);
        assert!(painted.quads.iter().any(|quad| quad.rect == bar && quad.color == accent));
        let chosen = label(&painted, selected);
        assert!(!chosen.is_empty());
        for (edges, color) in chosen {
            assert_eq!(color, ink_of(painted.colors.selected_label));
            assert!(edges.0 >= row.x + bar_w, "the label clears the bar");
        }
        let other = label(&painted, selected + 1);
        assert!(!other.is_empty());
        assert!(other.iter().all(|(_, color)| *color == ink_of(painted.colors.label)));
    }
    let painted = paint(&mut copy_command(false), &theme, &Fonts::tracked(1.0), (900.0, 700.0));
    let disabled = label(&painted, 0);
    assert!(!disabled.is_empty());
    assert!(disabled.iter().all(|(_, color)| *color == ink_of(painted.colors.dim)));
}

/// Every key of a shortcut has its own cap at the right end of the row, with its name inside: in the
/// accent on the selected row, in the label color elsewhere. A row the list's edge cuts keeps its
/// caps inside the list, and a row with no room for them draws none.
#[test]
fn a_shortcut_draws_one_cap_for_each_key() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let theme = Theme::default();
    let ink_of = |color| crate::color::chrome_color_to_linear_rgba(ink(color));
    for scale in [1.0, 1.25, 2.0] {
        let fonts = Fonts::tracked(scale);
        for selected in [true, false] {
            let mut palette = copy_command(true);
            palette.set_query("Copy");
            assert!(palette.len() > 1, "another row can take the selection");
            let row_index = (0..palette.len())
                .find(|index| palette.shortcut_hint_for_visible_index(*index).is_some())
                .expect("the bound command");
            while (palette.selected() == row_index) != selected {
                palette.move_selection_down();
            }
            let mut painted = paint(&mut palette, &theme, &fonts, (900.0 * scale, 700.0 * scale));
            let row = *painted.layout.rows.iter().find(|row| row.item_index == row_index).unwrap();
            let colors = painted.colors;
            let caps = |painted: &Painted| -> Vec<Rect> {
                let key = colors.key.to_rgba_f32_linear(1.0);
                let keys = painted.quads.iter().filter(|quad| quad.color == key);
                let (sw, sh) = painted.surface;
                keys.map(|quad| {
                    let (x, y, w, h) = crate::cursor::ndc_rect_px(quad.rect, sw, sh);
                    Rect { x, y, w, h }
                })
                .collect()
            };
            let drawn = caps(&painted);
            assert_eq!(drawn.len(), 3, "Control, Alt and C at {scale}");
            let last = drawn.iter().map(|cap| cap.x + cap.w).fold(0.0, f32::max);
            let inner_right = row.line.x + row.line.w - PALETTE_ROW_PAD_X * scale;
            assert!((inner_right - last - scale).abs() <= 1.0, "right-aligned, inside its border");
            let edge = if selected { colors.accent } else { colors.border };
            let edges_drawn =
                painted.quads.iter().filter(|quad| quad.color == edge.to_rgba_f32_linear(1.0));
            assert!(edges_drawn.count() >= 3);
            let name = ink_of(if selected { colors.selected_label } else { colors.label });
            for cap in &drawn {
                assert!(cap.y >= row.line.y && cap.y + cap.h <= row.line.y + row.line.h);
                let glyphs = painted.glyphs_in(*cap);
                assert!(glyphs.iter().all(|glyph| glyph.0 >= cap.x && glyph.2 <= cap.x + cap.w));
            }
            // The bundled test font has no modifier signs, so only the letter is sure to draw ink.
            let letter = drawn.iter().max_by(|left, right| left.x.total_cmp(&right.x)).unwrap();
            assert_eq!(painted.glyphs_in(*letter).len(), 1, "the key's name is in its cap");
            let mut named = painted.glyphs.iter().filter(|glyph| {
                let edges = edges(glyph, painted.surface);
                let inside = |cap: &Rect| edges.0 >= cap.x && edges.2 <= cap.x + cap.w;
                edges.1 >= letter.y && edges.3 <= letter.y + letter.h && drawn.iter().any(inside)
            });
            assert!(named.all(|glyph| glyph.color == name));
            // Cut the row through its caps and paint the boxes again.
            let index =
                painted.layout.rows.iter().position(|row| row.item_index == row_index).unwrap();
            painted.layout.rows[index].rect.h = 12.0 * scale;
            painted.repaint(&theme, &fonts);
            let bottom = row.rect.y + 12.0 * scale;
            assert!(caps(&painted).iter().all(|cap| cap.y + cap.h <= bottom + 0.01));
        }
    }
    let mut palette = copy_command(true);
    let narrow = paint(&mut palette, &theme, &Fonts::sized(30.0, 1.0), (280.0, 700.0));
    let key = narrow.colors.key.to_rgba_f32_linear(1.0);
    assert!(narrow.quads.iter().all(|quad| quad.color != key), "no room, no caps");
}

/// A selected row that the list's edge cuts to a sliver draws no bar: a bar without height would
/// still paint a line, below the list.
#[test]
fn a_selected_row_cut_to_a_sliver_draws_no_bar() {
    let theme = Theme::default();
    let mut layout = PaletteLayout::compute(&mut open_palette(), 900.0, 700.0, 2.0, 1.0).unwrap();
    let selected = layout.selected_row.unwrap();
    let mut accents_at = |height: f32| {
        layout.rows[selected].rect.h = height;
        let (mut quads, mut glyphs) = (Vec::new(), Vec::new());
        let mut painter = PalettePainter {
            layout: &layout,
            colors: PaletteColors::from_theme(&theme),
            scrim: [0.0; 4],
            scale: 1.0,
            surface: (900.0, 700.0),
            atlas: &mut GlyphAtlas::new(16, 16),
            quads: &mut quads,
            glyphs: &mut glyphs,
        };
        painter.paint_boxes();
        let accent = painter.colors.accent.to_rgba_f32_linear(1.0);
        quads.iter().filter(|quad| quad.color == accent).count()
    };
    // The query field's border is the one other accent quad.
    assert_eq!(accents_at(32.0), 2);
    assert_eq!(accents_at(PALETTE_ROW_BAR_INSET * 2.0), 1);
    assert_eq!(accents_at(1.0), 1);
}

/// A disabled command says why at the right of its row at every panel width: whole where it fits,
/// else cut, and in the narrowest panels the label is cut too rather than losing the reason. Its
/// shortcut is not drawn.
#[test]
fn a_disabled_row_always_shows_its_reason() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let fonts = Fonts::tracked(1.0);
    let letters = |text: &str| text.chars().filter(|character| *character != ' ').count();
    let (label, reason) = (letters("Copy to Clipboard"), letters("No text selected"));
    let mut palette = copy_command(false);
    let mut parts = |width: f32| {
        let painted = paint(&mut palette, &Theme::default(), &fonts, (width, 700.0));
        assert_eq!(painted.layout.row_notes[0].as_deref(), Some("No text selected"));
        row_parts(&painted)
    };
    assert_eq!(parts(900.0), (label, reason));
    assert_eq!(parts(420.0), (label, reason));
    let (shown_label, shown_reason) = parts(360.0);
    assert_eq!(shown_label, label, "the reason gives way first");
    assert!((5..reason).contains(&shown_reason), "the reason is cut, not dropped: {shown_reason}");
    for width in [330.0, 300.0, 260.0, 240.0] {
        let (shown_label, shown_reason) = parts(width);
        assert!(shown_label >= 3, "width {width}: the label is still there: {shown_label}");
        assert!(shown_reason >= 4, "width {width}: the reason is still there: {shown_reason}");
    }
    assert!(parts(260.0).0 < label, "then the label is cut");
}

/// No configured padding hides the reason: the smallest window of 30 columns and wider ones show its
/// start beside the start of the label, at every scale and with a large font.
#[test]
fn every_padding_leaves_room_for_the_start_of_the_reason() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let mut palette = copy_command(false);
    let sizes = [1.0, 1.5, 2.0, 3.0].map(|scale| (13.0, scale));
    for (size, scale) in sizes.into_iter().chain([(20.0, 1.0), (20.0, 2.0)]) {
        let fonts = Fonts::sized(size, scale);
        // A 13 px font has columns of about 8 px, and 264 px hold 30 of them with their margins.
        let smallest = (264.0 * size / 13.0).floor();
        for width in [smallest, smallest + 60.0, smallest + 156.0, 1200.0] {
            for padding in [0.0, 2.0, 40.0, 80.0, 120.0, 300.0, 5000.0, f32::INFINITY] {
                let surface = ((width * scale).floor(), 700.0 * scale);
                let painted =
                    paint_padded(&mut palette, &Theme::default(), &fonts, surface, padding);
                let (label, reason) = row_parts(&painted);
                let case = format!("{size} px at {scale}, {width} wide, padding {padding}");
                assert!(label >= 3, "{case}: {label} glyphs of the label");
                assert!(reason >= 4, "{case}: {reason} glyphs of the reason");
            }
        }
    }
}

/// The label of a command that can run is cut before its shortcut is.
#[test]
fn a_narrow_row_cuts_the_label_before_the_shortcut() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let fonts = Fonts::tracked(1.0);
    let mut palette = copy_command(true);
    let mut parts =
        |width: f32| row_parts(&paint(&mut palette, &Theme::default(), &fonts, (width, 700.0)));
    let (label, shortcut) = parts(900.0);
    let (narrow_label, narrow_shortcut) = parts(260.0);
    assert!(narrow_label < label, "{narrow_label} of {label}");
    assert_eq!(narrow_shortcut, shortcut);
}

/// A confirmation page's long explanation wraps onto a second line inside its row instead of being
/// cut, and its title takes no caret.
#[test]
fn a_confirmation_explains_itself_in_full() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let fonts = Fonts::tracked(1.0);
    let sentence = "The program receives the clipboard text, which may hold a password or another \
                    secret you copied.";
    let mut palette = CommandPalette::new();
    palette.start_confirm("Allow?", "Allow", "Deny", vec![sentence.into()]);
    let painted = paint(&mut palette, &Theme::default(), &fonts, (900.0, 700.0));
    assert!(painted.field.is_none(), "a title is not an editable field");
    let row = painted.layout.rows[2].line;
    let glyphs = painted.glyphs_in(row);
    let letters = sentence.chars().filter(|character| !character.is_whitespace()).count();
    assert_eq!(glyphs.len(), letters, "no character is lost");
    assert!(glyphs.iter().all(|glyph| glyph.1 >= row.y && glyph.3 <= row.y + row.h));

    // A title just too wide for the body size takes one smaller line in the middle of its field.
    palette.start_confirm("M".repeat(64), "Allow", "Deny", Vec::new());
    let painted = paint(&mut palette, &Theme::default(), &fonts, (900.0, 700.0));
    let field = painted.layout.query_row;
    let title: Vec<_> =
        painted.glyphs_in(field).into_iter().filter(|glyph| glyph.0 < field.x + 480.0).collect();
    assert!(title.len() > 50, "the title is drawn");
    let middle = field.y + field.h * 0.5;
    assert!(title.iter().all(|glyph| glyph.1 < middle && glyph.3 > middle), "one centered line");
}

/// Both presenters cut the last row at the list's edge: below it only the panel shows, above it the
/// row's text does, and the two frames agree on every pixel of the panel's flat areas.
#[test]
fn both_presenters_cut_the_last_row_cleanly() {
    let _font_lock = crate::lib_tests::TRACKED_FONT_STACK_LOCK.lock().expect("font fixture lock");
    let fonts = Fonts::tracked(1.0);
    let theme = Theme::bundled_default();
    let mut painted = paint(&mut open_palette(), &theme, &fonts, (700.0, 600.0));
    let background = painted.colors.field;
    let list = painted.layout.list;
    let last = *painted.layout.rows.last().unwrap();
    assert!(last.rect.h < last.line.h, "test setup: the last row is cut");
    let panel = [painted.colors.panel.blue, painted.colors.panel.green, painted.colors.panel.red];
    let software = painted.software(background);
    let width = painted.surface.0 as u32;
    let pixels = painted.hardware(background);
    let close = |pixel: [u8; 4]| {
        pixel[..3].iter().zip(panel).all(|(channel, expected)| channel.abs_diff(expected) <= 1)
    };
    let columns = list.x as u32 + 4..(list.x + list.w) as u32 - 4;
    let edge = (list.y + list.h) as u32;
    for column in columns.clone() {
        for row in edge..edge + 12 {
            assert!(close(software.pixel_bgra_at(column, row).unwrap()), "CPU {column},{row}");
            assert!(close(pixels[(row * width + column) as usize]), "GPU {column},{row}");
        }
    }
    let cut_row = last.rect.y as u32..edge;
    let inked = |pixel: &dyn Fn(u32, u32) -> [u8; 4]| {
        cut_row.clone().any(|row| columns.clone().any(|column| !close(pixel(column, row))))
    };
    assert!(inked(&|column, row| software.pixel_bgra_at(column, row).unwrap()));
    assert!(inked(&|column, row| pixels[(row * width + column) as usize]));
}
