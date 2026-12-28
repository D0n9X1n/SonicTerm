//! Colors a program set for its own pane with OSC 4, 10, 11, 12, 17, 19 and 21, over the theme
//! defaults.
//!
//! The parser owns one store per pane and the renderer reads it borrowed for a frame, so both
//! agree on which entries a program overrode. An entry records presence, not a difference from
//! the theme: an override equal to today's default still masks a later theme change. The
//! generation is separate from presence: the owner advances it once per request that changed a
//! drawn color, so a storage-only change costs no repaint.

use std::sync::atomic::{AtomicU64, Ordering};

/// One sRGB color, 8 bits per channel.
pub type Rgb = (u8, u8, u8);

/// The dynamic colors a program can set and reset (OSC 10/11/12/17/19, their 110-series resets,
/// and the matching OSC 21 keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DynamicColor {
    /// Default foreground, OSC 10.
    Foreground,
    /// Default background, OSC 11.
    Background,
    /// Text cursor, OSC 12.
    Cursor,
    /// Selection background, OSC 17.
    SelectionBackground,
    /// Selection foreground, OSC 19.
    SelectionForeground,
    /// The glyph under a block cursor, OSC 21 `cursor_text`.
    CursorText,
}

/// Source of store generations, shared by every store in the process so no two states of two
/// stores carry the same value; a renderer cache salted with a generation cannot mix panes.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// A program's color overrides for one pane: the six dynamic colors and the 256-entry palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorOverrides {
    foreground: Option<Rgb>,
    background: Option<Rgb>,
    cursor: Option<Rgb>,
    selection_background: Option<Rgb>,
    selection_foreground: Option<Rgb>,
    cursor_text: Option<Rgb>,
    /// DECSCNM: the default foreground and background are drawn swapped.
    reversed: bool,
    /// Palette entries; an entry is meaningful only while its bit in `palette_mask` is set.
    palette: [Rgb; 256],
    /// One bit per palette index: set while that index holds a program override.
    palette_mask: [u64; 4],
    /// Changes when the owner commits a drawn color change; 0 until the first one.
    generation: u64,
}

impl Default for ColorOverrides {
    fn default() -> Self {
        Self {
            foreground: None,
            background: None,
            cursor: None,
            selection_background: None,
            selection_foreground: None,
            cursor_text: None,
            reversed: false,
            palette: [(0, 0, 0); 256],
            palette_mask: [0; 4],
            generation: 0,
        }
    }
}

impl ColorOverrides {
    /// Whether the program changed nothing, so the pane draws with the theme only.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.foreground.is_none()
            && self.background.is_none()
            && self.cursor.is_none()
            && self.selection_background.is_none()
            && self.selection_foreground.is_none()
            && self.cursor_text.is_none()
            && !self.reversed
            && self.palette_mask == [0; 4]
    }

    /// An identity of the drawn overrides: it changes each time the owner calls
    /// [`ColorOverrides::advance_generation`] and is unique across every store in the process, so
    /// caches can key on it; 0 until the first advance.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The program's override of `target`, if it set one.
    #[must_use]
    pub fn dynamic(&self, target: DynamicColor) -> Option<Rgb> {
        match target {
            DynamicColor::Foreground => self.foreground,
            DynamicColor::Background => self.background,
            DynamicColor::Cursor => self.cursor,
            DynamicColor::SelectionBackground => self.selection_background,
            DynamicColor::SelectionForeground => self.selection_foreground,
            DynamicColor::CursorText => self.cursor_text,
        }
    }

    /// Whether the pane's default foreground and background are drawn swapped (DECSCNM).
    #[must_use]
    pub fn reversed(&self) -> bool {
        self.reversed
    }

    /// Swap the drawn default colors, or stop swapping them; whether that changed. The generation
    /// does not move.
    pub fn set_reversed(&mut self, reversed: bool) -> bool {
        std::mem::replace(&mut self.reversed, reversed) != reversed
    }

    /// The program's override of palette entry `index`, if it set one.
    #[must_use]
    pub fn palette(&self, index: u8) -> Option<Rgb> {
        let (word, bit) = mask_position(index);
        (self.palette_mask[word] & bit != 0).then(|| self.palette[usize::from(index)])
    }

    /// Store `color` as the override of `target`, or remove the override on `None`; whether the
    /// stored entry changed. The generation does not move.
    pub fn set_dynamic(&mut self, target: DynamicColor, color: Option<Rgb>) -> bool {
        let slot = match target {
            DynamicColor::Foreground => &mut self.foreground,
            DynamicColor::Background => &mut self.background,
            DynamicColor::Cursor => &mut self.cursor,
            DynamicColor::SelectionBackground => &mut self.selection_background,
            DynamicColor::SelectionForeground => &mut self.selection_foreground,
            DynamicColor::CursorText => &mut self.cursor_text,
        };
        let changed = *slot != color;
        *slot = color;
        changed
    }

    /// Store `color` as the override of palette entry `index`, or remove it on `None`; whether
    /// the stored entry changed. The generation does not move.
    pub fn set_palette(&mut self, index: u8, color: Option<Rgb>) -> bool {
        if self.palette(index) == color {
            // When: the stored `palette` entry already equals `color`, nothing changes.
            return false;
        }
        let (word, bit) = mask_position(index);
        match color {
            Some(rgb) => {
                self.palette[usize::from(index)] = rgb;
                self.palette_mask[word] |= bit;
            }
            None => self.palette_mask[word] &= !bit,
        }
        true
    }

    /// Remove every palette override, keeping the dynamic colors (RIS and a bare OSC 104);
    /// whether any entry was stored. The generation does not move.
    pub fn clear_palette(&mut self) -> bool {
        let changed = self.palette_mask != [0; 4];
        self.palette_mask = [0; 4];
        changed
    }

    /// Give the store a new process-unique generation, once per request that changed a drawn
    /// color, so every renderer cache keyed on the old one misses.
    // Ordering: NEXT_GENERATION.fetch_add is Relaxed: it hands out distinct values and
    // publishes no other memory.
    pub fn advance_generation(&mut self) {
        self.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

/// The `palette_mask` word and bit of palette entry `index`.
fn mask_position(index: u8) -> (usize, u64) {
    (usize::from(index / 64), 1u64 << (index % 64))
}

#[cfg(test)]
#[path = "color_overrides_tests.rs"]
mod color_overrides_tests;
