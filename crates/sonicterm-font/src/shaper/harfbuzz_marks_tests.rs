//! Marks that HarfBuzz places by glyph size, because the font has no rules for them.

use super::*;
use crate::locator::{FontDataHandle, FontDataSource, FontOrigin};
use std::path::PathBuf;

/// Letters that each carry several marks the test font has glyphs for.
const STACKED: &str =
    "x\u{301}\u{302}\u{308} b\u{300}\u{308}\u{301} q\u{302}\u{300} m\u{308}\u{302}\u{301}";

/// A copy of a text font without its placement rules, deleted when dropped.
struct FontWithoutMarkRules(PathBuf);

impl FontWithoutMarkRules {
    /// Rename the `GPOS` and `GDEF` records in the table directory, so no reader finds the tables.
    fn new(name: &str) -> Self {
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("test-fonts/rec-mono/RecMonoSt.Helens-Regular.ttf");
        let mut bytes = std::fs::read(source).unwrap();
        let table_count = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        for record in bytes[12..12 + table_count * 16].as_chunks_mut::<16>().0 {
            if matches!(&record[..4], b"GPOS" | b"GDEF") {
                record[0] = b'X';
            }
        }
        let file = format!("sonicterm-marks-{name}-{}.ttf", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    /// A shaper whose only face streams this file from disk.
    fn shaper(&self) -> HarfbuzzShaper {
        let face = ParsedFont::from_locator(&FontDataHandle {
            source: FontDataSource::OnDisk(self.0.clone()),
            index: 0,
            variation: 0,
            origin: FontOrigin::BuiltIn,
            coverage: None,
        })
        .unwrap();
        let config = config::ConfigHandle::new(config::Config::default());
        HarfbuzzShaper::new(&config, &[face], 1).unwrap()
    }
}

// Lifecycle: `FontWithoutMarkRules` removes the file it wrote.
impl Drop for FontWithoutMarkRules {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The glyphs of `text` at `size` and `dpi`, and how often shaping it read the font file.
fn shape(shaper: &HarfbuzzShaper, text: &str, size: f64, dpi: u32) -> (Vec<GlyphInfo>, usize) {
    let before = ftwrap::file_reads();
    let glyphs = shaper
        .shape(text, size, dpi, &mut Vec::new(), None, Direction::LeftToRight, None, None)
        .unwrap();
    (glyphs, ftwrap::file_reads() - before)
}

/// The sizes that place a mark are kept, so a frame that repeats the text needs no font file.
#[test]
fn shaping_the_same_marks_again_reads_no_font_file() {
    let font = FontWithoutMarkRules::new("again");
    let shaper = font.shaper();
    let (first, cold_reads) = shape(&shaper, STACKED, 14.0, 144);
    let (second, warm_reads) = shape(&shaper, STACKED, 14.0, 144);
    assert!(cold_reads > 0, "the first shape has to load the glyphs");
    assert!(first.iter().all(|glyph| glyph.glyph_pos != 0), "the font has every glyph");
    assert!(first.iter().any(|glyph| glyph.y_offset.get() != 0.0), "marks are stacked: {first:?}");
    assert_eq!(first, second);
    assert_eq!(warm_reads, 0);
}

/// Sizes measured at one text size or resolution never place marks at another: a shaper that has
/// changed size gives what a new one gives, there and back.
#[test]
fn a_size_change_measures_the_marks_again() {
    let font = FontWithoutMarkRules::new("resize");
    let used = font.shaper();
    for (size, dpi) in [(14.0, 144), (22.0, 144), (22.0, 72), (14.0, 144)] {
        let (glyphs, _) = shape(&used, STACKED, size, dpi);
        let (fresh, _) = shape(&font.shaper(), STACKED, size, dpi);
        assert_eq!(glyphs, fresh, "{size} at {dpi}");
    }
}
