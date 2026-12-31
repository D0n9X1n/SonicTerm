//! The tab close icon and the title fade beside it, drawn with the bundled fonts and no device.

use super::super::core_tests::font_fixture_lock;
use super::*;
use crate::chrome_text::layout_with_raster_variant;
use sonicterm_text::glyph_atlas::GlyphAtlas;

const SURFACE: (f32, f32) = (600.0, 80.0);
/// Raster size of the title font at a 13.5 pt body font and a scale of 2.
const TITLE_PX: f32 = 29.0;
/// Raster size of the close cross beside that title.
const CLOSE_PX: f32 = 25.0;

/// The tab-title stack as an install has it: a text face and the bundled Nerd Font.
fn title_stack() -> sonicterm_engine::FontStack {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    sonicterm_engine::FontStack::try_new_with_font_dirs_for_test(
        &[("Rec Mono St.Helens", false), ("Symbols Nerd Font Mono", true)],
        vec![root.join("../sonicterm-font/test-fonts/rec-mono"), root.join("../../assets/fonts")],
        f64::from(TITLE_PX),
        72,
        1.0,
    )
    .unwrap()
}

/// `text` laid out at `size_px`, the native size of its stack, from `left_px`.
fn layout_at(text: &str, size_px: f32, left_px: f32) -> ChromeTextLayout {
    let stack = title_stack().with_font_size(f64::from(size_px));
    layout_with_raster_variant(
        &stack,
        &mut stack.clone(),
        &mut GlyphAtlas::new(512, 512),
        text,
        ChromeColor::WHITE,
        ChromeAttrs::default(),
        size_px,
        size_px,
        (left_px, 50.0),
        SURFACE,
        None,
        GlyphRasterVariant::Normal,
    )
}

/// `text` laid out as the tab bar lays out a title, from `left_px`.
fn title(text: &str, left_px: f32) -> ChromeTextLayout {
    layout_at(text, TITLE_PX, left_px)
}

/// `[left, top, right, bottom]` of an NDC rectangle, in surface pixels.
fn edges_px(rect: [f32; 4]) -> [f32; 4] {
    [
        (rect[0] + 1.0) * 0.5 * SURFACE.0,
        (1.0 - rect[1] - rect[3]) * 0.5 * SURFACE.1,
        (rect[0] + rect[2] + 1.0) * 0.5 * SURFACE.0,
        (1.0 - rect[1]) * 0.5 * SURFACE.1,
    ]
}

/// The icon's drawn ink, not its advance, is centered in the square to within half a pixel, on
/// whole pixels, wherever the square is; its colors follow its state.
#[test]
fn the_close_icon_is_centered_by_its_ink_and_colored_by_its_state() {
    let _lock = font_fixture_lock();
    let bar = [0.1, 0.1, 0.1, 1.0];
    let (rest, active) = (ChromeColor::rgb(146, 131, 116), ChromeColor::rgb(250, 189, 47));
    let [rest_ink, active_ink] = [rest, active].map(crate::color::chrome_color_to_linear_rgba);
    for (icon, ink, fill) in [
        (CloseIcon::Rest, rest_ink, None),
        (CloseIcon::Hovered, active_ink, Some(with_premultiplied_alpha(active_ink, 0.14))),
        (CloseIcon::Held, bar, Some(active_ink)),
    ] {
        for left in [40.0, 301.5] {
            let square = TabTitleRect { x: left, y: 16.0, w: 48.0, h: 48.0 };
            let glyph = layout_at(&CLOSE_GLYPH.to_string(), CLOSE_PX, 0.0);
            assert_eq!(glyph.glyphs.len(), 1, "the bundled Nerd Font draws the icon");
            let (mut quads, mut glyphs) = (Vec::new(), Vec::new());
            let colors = close_icon_colors(icon, rest, active, bar);
            emit_close_icon((&mut quads, &mut glyphs), glyph, square, colors, SURFACE);

            assert_eq!(glyphs.len(), 1);
            assert_eq!(glyphs[0].color, ink, "{icon:?}");
            let [ink_left, ink_top, ink_right, ink_bottom] = edges_px(glyphs[0].rect);
            assert!(((ink_left + ink_right) * 0.5 - left - 24.0).abs() <= 0.51, "{icon:?} {left}");
            assert!(((ink_top + ink_bottom) * 0.5 - 40.0).abs() <= 0.51);
            assert!((ink_left - ink_left.round()).abs() < 0.01, "on a whole pixel");
            assert!((20.0..32.0).contains(&(ink_right - ink_left)));

            assert_eq!(quads.len(), usize::from(fill.is_some()), "{icon:?}");
            if let Some(fill) = fill {
                assert_eq!(quads[0].color, fill, "{icon:?}");
                assert_eq!(quads[0].size_px, [48.0, 48.0]);
                assert_eq!(quads[0].radius_px, 8.0);
                let [fill_left, fill_top, ..] = edges_px(quads[0].rect);
                assert!((fill_left - left).abs() < 0.01 && (fill_top - 16.0).abs() < 0.01);
            }
        }
    }
}

/// A title that runs under the icon fades by position: untouched before the fade, weaker towards
/// its end, and gone past it. No letter moves, and one that ends before the fade is unchanged.
#[test]
fn a_title_fades_out_before_the_close_icon_without_moving() {
    let _lock = font_fixture_lock();
    let whole = title("release-packaging", 20.0);
    let (end_px, fade_px) = (230.0, 35.0);
    let mut faded = whole.clone();
    fade_title_before(&mut faded, end_px, fade_px, SURFACE.0);

    assert!(faded.glyphs.len() < whole.glyphs.len(), "letters past the end are gone");
    let mut weakest = 1.0_f32;
    for (after, before) in faded.glyphs.iter().zip(&whole.glyphs) {
        assert_eq!((after.rect, after.uv), (before.rect, before.uv), "no letter moves");
        let right = edges_px(after.rect)[2];
        assert!(right < end_px);
        let alpha = after.color[3];
        assert!(alpha <= weakest, "the fade never gets stronger towards the icon");
        assert_eq!(alpha == 1.0, right <= end_px - fade_px, "right {right}, alpha {alpha}");
        assert_eq!(after.color, scale_premultiplied_alpha(before.color, alpha));
        weakest = alpha;
    }
    assert!(weakest > 0.0 && weakest < 0.6, "the last kept letters are faint: {weakest}");

    let short = title("zsh", 20.0);
    let mut kept = short.clone();
    fade_title_before(&mut kept, end_px, fade_px, SURFACE.0);
    let drawn = |layout: &ChromeTextLayout| -> Vec<_> {
        layout.glyphs.iter().map(|glyph| (glyph.rect, glyph.color)).collect()
    };
    assert_eq!(drawn(&kept), drawn(&short));
}

/// The outline of a character no font has fades by the same rule as the letters.
#[test]
fn a_missing_character_box_fades_with_the_title() {
    let at = |left: f32| QuadInstance {
        rect: px_to_ndc(left, 20.0, 10.0, 1.0, SURFACE.0, SURFACE.1),
        color: [0.5, 0.5, 0.5, 0.5],
        ..Default::default()
    };
    let mut layout = ChromeTextLayout {
        missing_boxes: vec![at(20.0), at(80.0), at(120.0)],
        ..Default::default()
    };
    fade_title_before(&mut layout, 100.0, 40.0, SURFACE.0);
    let alphas: Vec<f32> = layout.missing_boxes.iter().map(|quad| quad.color[3]).collect();
    assert_eq!(alphas.len(), 2);
    assert_eq!(alphas[0], 0.5);
    assert!((alphas[1] - 0.125).abs() < 0.001, "{alphas:?}");
}

/// The bar draws the icon in the rectangle its hit test uses, on the hovered tab only, and hover
/// reaches neither the kept title's key nor its placement.
#[test]
fn the_bar_draws_the_icon_in_its_hit_rectangle_and_keeps_the_title_key() {
    let source = include_str!("core_assemble_tabs.rs").replace("\r\n", "\n");
    let loop_start = source.find("let hovered = ").expect("hover test");
    let shown = source.find("close_icon.filter(|_| hovered && t.close_x_rect.w > 0.0)");
    assert!(shown.expect("only the hovered tab shows an icon") > loop_start);
    assert_eq!(source.matches("emit_close_icon(").count(), 2, "one call and the function");
    let start = source.find("let probe = ").expect("title probe");
    let end = start + source[start..].find("};").expect("probe end");
    let placement = source.find("tab_title_block_placement(\n").expect("placement");
    let placement_end = placement + source[placement..].find(");").expect("placement end");
    for (name, text) in [("key", &source[start..end]), ("place", &source[placement..placement_end])]
    {
        assert!(!text.contains("hover") && !text.contains("close"), "{name}: {text}");
    }
}
