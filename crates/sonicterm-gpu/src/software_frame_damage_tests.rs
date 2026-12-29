//! Compare every retained byte with a fresh composition, including pixels outside the write area.

use super::software_frame_tests::*;
use super::*;

/// The changing quad crosses translucent layers and a vertically varying tile. Replaying more
/// than the cleared pixels double-blends the shoulders; rebasing the UV loses the tile's middle.
#[test]
fn software_frame_area_matches_fresh_pixels_after_every_edit_and_erase() {
    let clear = [0.02, 0.1, 0.2, 0.5];
    let mut atlas = GlyphAtlas::new(16, 16);
    let tile = atlas
        .get_or_insert(
            GlyphKey::new('M', false, false),
            &mut TileRasterizer(RasterTile {
                width: 1,
                height: 8,
                offset_x: 0,
                offset_y: 0,
                advance: 1.0,
                coverage: (0..8u8)
                    .flat_map(|row| [row * 20, row * 8, 180 - row * 16, 200])
                    .collect(),
                is_color: false,
                is_subpixel: true,
            }),
        )
        .unwrap();
    let glyph = GlyphInstance {
        rect: px_to_ndc(3.0, 0.4999, 1.0, 8.0, 12.0, 10.0),
        uv: tile.uv,
        color: [0.4, 0.3, 0.2, 0.5],
        flags: [0.0, 1.0, 0.0, 0.0],
    };
    let scaled = GlyphInstance { rect: px_to_ndc(2.5, -0.5, 5.0, 10.5, 12.0, 10.0), ..glyph };
    let mut glyphs = vec![glyph, scaled];
    // Distinct rows of each source make a reset to the top texel visible in both sampling modes.
    for (character, colored, left) in [('C', true, 6.0), ('A', false, 9.0)] {
        let coverage = (0..8u8).map(|row| row * 25).collect::<Vec<_>>();
        let coverage = if colored {
            coverage.into_iter().flat_map(|value| [value, 12, 7, 200]).collect()
        } else {
            coverage
        };
        let info = atlas
            .get_or_insert(
                GlyphKey::new(character, false, false),
                &mut TileRasterizer(RasterTile {
                    width: 1,
                    height: 8,
                    offset_x: 0,
                    offset_y: 0,
                    advance: 1.0,
                    coverage,
                    is_color: colored,
                    is_subpixel: false,
                }),
            )
            .unwrap();
        for (offset, height) in [(0.0, 8.0), (1.0, 9.5)] {
            glyphs.push(GlyphInstance {
                rect: px_to_ndc(left + offset, 1.0, 1.0, height, 12.0, 10.0),
                uv: info.uv,
                flags: [if colored { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                ..glyph
            });
        }
    }
    let image = ImageInstance { rect_px: [4.0, 0.5, 6.0, 9.0], uv: tile.uv, sample_uv: tile.uv };
    let whole = px_to_ndc(0.0, 0.0, 12.0, 10.0, 12.0, 10.0);
    let rounded = QuadInstance::rounded(whole, [0.1, 0.2, 0.0, 0.4], [12.0, 10.0], 4.0);
    let line = QuadInstance::line(
        whole,
        [0.4, 0.0, 0.0, 0.5],
        [12.0, 10.0],
        [-5.0, -4.0],
        [5.0, 4.0],
        1.0,
    );
    for mode in [SubpixelAaMode::Off, SubpixelAaMode::Rgb, SubpixelAaMode::Bgr] {
        let mut retained = SoftwareFrame::new(12, 10, clear).unwrap();
        for (step, (edit, media)) in
            [(false, true), (true, true), (false, true), (false, false), (true, false)]
                .into_iter()
                .enumerate()
        {
            // The edit covers columns 1 to 11 and rows 3 to 7, so both areas hold it.
            let area = [
                None,
                Some(PixelRect { x: 0, y: 3, w: 12, h: 4 }),
                Some(PixelRect { x: 1, y: 3, w: 10, h: 4 }),
                None,
                Some(PixelRect { x: 1, y: 2, w: 10, h: 6 }),
            ][step];
            let mut fresh = SoftwareFrame::new(12, 10, clear).unwrap();
            retained.prepare_area(12, 10, clear, area).unwrap();
            let mut base = vec![rounded];
            if edit {
                base.push(QuadInstance::sharp(
                    px_to_ndc(1.0, 3.0, 10.0, 4.0, 12.0, 10.0),
                    [0.0, 0.0, 0.7, 0.8],
                ));
            }
            for frame in [&mut fresh, &mut retained] {
                frame.replace_quads(&[QuadInstance::sharp(
                    px_to_ndc(0.0, 0.0, 8.0, 10.0, 12.0, 10.0),
                    [0.1, 0.2, 0.1, 0.4],
                )]);
                frame.draw_layers_with_subpixel_aa(
                    &atlas,
                    &atlas,
                    mode,
                    &base,
                    if media { std::slice::from_ref(&image) } else { &[] },
                    &glyphs,
                    &[line],
                    &[glyph],
                );
            }
            assert_eq!(retained.pixels, fresh.pixels, "{mode:?} step {step}");
            let area = area.unwrap_or(PixelRect { x: 0, y: 0, w: 12, h: 10 });
            assert_eq!(retained.write_rows, area.y as u32..area.bottom() as u32);
            assert_eq!(retained.write_cols, area.x as u32..area.right() as u32);
        }
    }
}

/// The rows that may have changed are those of the last area, or all of them once everything was painted again.
/// Their bytes start at the first of them.
#[test]
fn the_written_rows_are_those_a_window_lacks() {
    let mut frame = SoftwareFrame::new(3, 8, [0.0; 4]).unwrap();
    assert_eq!((frame.width(), frame.height(), frame.written_rows()), (3, 8, 0..8));
    for (rows, color, byte) in [(0..1, [1.0; 4], 255), (7..8, [1.0; 4], 255), (2..5, [1.0; 4], 255)]
    {
        let area = PixelRect { x: 1, y: rows.start as i32, w: 1, h: rows.end - rows.start };
        frame.prepare_area(3, 8, color, Some(area)).unwrap();
        assert_eq!(frame.written_rows(), rows);
        let bytes = frame.row_bytes(rows.clone());
        assert_eq!(bytes.len(), rows.len() * 12, "whole rows, whatever columns changed");
        assert!(bytes.chunks(12).all(|row| row[4..8] == [byte; 4]), "{rows:?}");
        assert_eq!(bytes.as_ptr(), frame.pixels[rows.start as usize * 12..].as_ptr());
    }
    frame.prepare_area(3, 6, [0.0; 4], None).unwrap();
    assert_eq!(frame.written_rows(), 0..6);
    assert_eq!(frame.row_bytes(0..6), frame.pixels);
}

/// A resize, restore, empty or out-of-range area must never leave pixels of the previous scene.
#[test]
fn software_frame_rejects_unusable_areas_by_repainting_everything() {
    let mut retained = SoftwareFrame::new(6, 8, [1.0; 4]).unwrap();
    let area = |x, y, w, h| PixelRect { x, y, w, h };
    let inside = area(0, 1, 6, 2);
    for (height, area) in [
        (5, inside),
        (8, inside),
        (8, area(0, 4, 6, 0)),
        (8, area(0, 4, 6, 5)),
        (8, area(-1, 4, 6, 2)),
        (8, area(1, 4, 6, 2)),
    ] {
        retained.pixels.fill(255);
        retained.prepare_area(6, height, [0.0; 4], Some(area)).unwrap();
        assert_eq!((retained.write_rows.clone(), retained.write_cols.clone()), (0..height, 0..6));
        assert!(retained.pixels.iter().all(|byte| *byte == 0));
    }
}
