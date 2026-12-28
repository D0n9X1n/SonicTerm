//! Cell value types: color, attribute flags, single grid cell.
//!
//! # Compact layout (P1)
//!
//! [`Cell`] is sized to fit in **24 bytes** on a 64-bit target. The hot
//! fields (`ch`, `fg`, `bg`, `flags`) stay inline; the rare attributes
//! (OSC-8 hyperlink id and trailing zero-width codepoints that form a
//! grapheme cluster with `ch`) are externalized to
//! [`FatAttributes`] behind an [`Option<Box<FatAttributes>>`]. A default
//! cell does **not** allocate — the box is only materialized the first
//! time a rare attribute is set.
//!
//! The shape mirrors WezTerm's `wezterm-cell::CellAttributes`
//! externalization pattern: pay 8 bytes (one nullable pointer) for the
//! 99 %+ of cells that have no hyperlink and no combining extras, and
//! pay the full fat allocation only for the few that do.

use serde::{Deserialize, Serialize};

use crate::cluster_text::ClusterText;
use crate::hyperlink_id::HyperlinkId;

/// 24-bit RGB color or an indexed palette slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Color {
    /// The terminal's default foreground or background color.
    #[default]
    Default,
    /// An indexed palette slot (0–255 ANSI/xterm palette).
    Indexed(u8),
    /// A 24-bit truecolor RGB triple.
    Rgb(u8, u8, u8),
}

/// Terminal underline variant selected by SGR 4 / 4:n.
///
/// This mirrors the underline styles common to xterm and WezTerm:
/// single, double, curly, dotted, and dashed. The default rendering style is
/// [`UnderlineStyle::Single`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum UnderlineStyle {
    /// A single straight underline.
    #[default]
    Single,
    /// Two straight underline strokes.
    Double,
    /// A curly / wavy underline.
    Curly,
    /// A dotted underline.
    Dotted,
    /// A dashed underline.
    Dashed,
}

bitflags::bitflags! {
    /// SGR-derived attribute flags carried per cell.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct CellFlags: u16 {
        /// Bold weight.
        const BOLD          = 1 << 0;
        /// Italic style.
        const ITALIC        = 1 << 1;
        /// Underline decoration.
        const UNDERLINE     = 1 << 2;
        /// Strike-through decoration.
        const STRIKETHROUGH = 1 << 3;
        /// Swap foreground and background.
        const INVERSE       = 1 << 4;
        /// Dim / faint intensity.
        const DIM           = 1 << 5;
        /// Hidden / concealed.
        const HIDDEN        = 1 << 6;
        /// Blinking text.
        const BLINK         = 1 << 7;
        /// Wide cell (occupies 2 columns)
        const WIDE          = 1 << 8;
        /// Continuation of a wide cell (right half)
        const WIDE_CONT     = 1 << 9;
        /// Printed while the shell's OSC 133 state was input; read only by prompt click-to-move,
        /// never by rendering, so [`Cell`]'s hash ignores it.
        const PROMPT_INPUT  = 1 << 10;
        /// A line along the top of the cell.
        const OVERLINE      = 1 << 11;
        /// A wide character that has only the one column of a grid one column wide. It is drawn and
        /// read as any other cell, and takes its second column when the grid has one for it.
        const NARROWED      = 1 << 12;
    }
}

/// What a cell owns for one combining mark: a box, with the mark inside it.
#[doc(hidden)]
pub const MARK_BOX_BYTES: usize = size_of::<FatAttributes>();

/// Rare per-cell attributes externalized behind a `Box` to keep the
/// hot [`Cell`] at 24 bytes.
///
/// Only allocated the first time a cell needs to carry a hyperlink
/// or trailing zero-width codepoints (combining marks, ZWJ sequences,
/// variation selectors). The default cell — plain ASCII space, no
/// link, no extras — leaves `Cell::fat` as `None` and pays nothing
/// beyond the inline pointer slot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FatAttributes {
    /// Optional OSC-8 hyperlink id this cell belongs to.
    pub hyperlink: Option<HyperlinkId>,
    /// Trailing zero-width codepoints (ZWJ, combining marks) that
    /// belong to this cluster, encoded as UTF-8. ZWJ sequences like
    /// 👨‍👩‍👧 (MAN + ZWJ + WOMAN + ZWJ + GIRL) arrive as five
    /// separate `put_char` calls; the four zero-width codepoints
    /// get appended here so the shaper sees the full cluster on a
    /// single shape pass.
    pub extras: Option<ClusterText>,
    /// Optional non-default underline style. The default single underline
    /// stays implicit so normal underlined cells do not allocate just for
    /// style metadata.
    pub underline_style: Option<UnderlineStyle>,
    /// Optional underline colour from SGR 58. `None` means underline follows
    /// the cell foreground, matching terminal defaults.
    pub underline_color: Option<Color>,
}

impl FatAttributes {
    /// Return `true` when no hyperlink, extra codepoints, underline style, or
    /// underline colour is stored. Used by setters to re-collapse to `None`
    /// when the last rare attribute clears.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.hyperlink.is_none()
            && self.extras.is_none()
            && self.underline_style.is_none()
            && self.underline_color.is_none()
    }
}

/// A single grid cell.
///
/// Size goal (P1): **`size_of::<Cell> <= 24`** on 64-bit
/// targets, asserted at compile time in `cell_tests.rs`. The four
/// inline fields account for 12 bytes (4 + 4 + 4 + 2) with 2 bytes
/// of trailing pad before the 8-byte [`Option<Box<FatAttributes>>`];
/// total 24. Grid capacity ceilings multiply this size, so growing
/// it inflates every per-pane memory budget.
#[derive(Debug, Clone, PartialEq, Eq)]
// Named by callers outside this crate.
#[allow(clippy::min_ident_chars)]
pub struct Cell {
    /// The lead character rendered in this cell.
    pub ch: char,
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// SGR attribute flags (bold, italic, wide, …).
    pub flags: CellFlags,
    /// Externalized rare attributes (hyperlink, grapheme cluster
    /// extras). `None` for the overwhelming majority of cells.
    /// Access via [`Cell::hyperlink`] / [`Cell::extras`] /
    /// [`Cell::set_hyperlink`] / [`Cell::set_extras`] —
    /// direct access is intentionally
    /// limited to keep the box lifecycle (alloc on first rare
    /// attr, collapse to `None` when last clears) in one place.
    fat: Option<Box<FatAttributes>>,
}

impl std::hash::Hash for Cell {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // `PROMPT_INPUT` changes no pixel, so row caches and line hashes must not see it; cells
        // that compare equal still hash equal, because equal flags stay equal once masked.
        self.ch.hash(state);
        self.fg.hash(state);
        self.bg.hash(state);
        self.flags.difference(CellFlags::PROMPT_INPUT).hash(state);
        self.fat.hash(state);
    }
}

impl Cell {
    /// Construct a plain cell with no rare attributes. Equivalent
    /// to `Cell { ch: character, fg, bg, flags, fat: None }`. Does **not**
    /// allocate.
    #[inline]
    pub const fn plain(character: char, fg: Color, bg: Color, flags: CellFlags) -> Self {
        Cell { ch: character, fg, bg, flags, fat: None }
    }

    /// Read the OSC-8 hyperlink id, if any.
    #[inline]
    pub fn hyperlink(&self) -> Option<HyperlinkId> {
        self.fat.as_ref().and_then(|fat| fat.hyperlink)
    }

    /// Read the trailing zero-width codepoint cluster, if any.
    #[inline]
    pub fn extras(&self) -> Option<&str> {
        self.fat.as_ref().and_then(|fat| fat.extras.as_ref()).map(ClusterText::as_str)
    }

    /// The length in bytes of the trailing zero-width cluster, zero for none.
    #[inline]
    pub fn extras_len(&self) -> usize {
        let extras = self.fat.as_ref().and_then(|fat| fat.extras.as_ref());
        extras.map_or(0, ClusterText::byte_len)
    }

    /// Read this cell's underline style. Cells without a fat style use the
    /// terminal default: a single straight underline.
    #[inline]
    pub fn underline_style(&self) -> UnderlineStyle {
        self.fat.as_ref().and_then(|fat| fat.underline_style).unwrap_or(UnderlineStyle::Single)
    }

    /// Read this cell's explicit underline colour, if SGR 58 set one.
    #[inline]
    pub fn underline_color(&self) -> Option<Color> {
        self.fat.as_ref().and_then(|fat| fat.underline_color)
    }

    /// What this cell's marks are, when they are its only rare attribute and short: zeros without any.
    #[doc(hidden)]
    #[inline]
    #[must_use]
    pub fn marks_key(&self) -> Option<[u64; 3]> {
        match self.fat.as_deref() {
            None => Some([0; 3]),
            Some(FatAttributes {
                hyperlink: None,
                extras: Some(marks),
                underline_style: None,
                underline_color: None,
            }) => marks.short_key(),
            Some(_) => None,
        }
    }

    /// Set the hyperlink id, allocating [`FatAttributes`] on first
    /// rare-attr write. Passing `None` clears the field and, if no
    /// other fat attribute remains, drops the box.
    #[inline]
    pub fn set_hyperlink(&mut self, id: Option<HyperlinkId>) {
        match (&mut self.fat, id) {
            (Some(fat), id) => {
                fat.hyperlink = id;
                if fat.is_empty() {
                    self.fat = None;
                }
            }
            (None, Some(id)) => {
                self.fat = Some(Box::new(FatAttributes {
                    hyperlink: Some(id),
                    extras: None,
                    underline_style: None,
                    underline_color: None,
                }));
            }
            (None, None) => {
                // When: both `fat` and `id` are absent, clearing a hyperlink needs no allocation or state change.
            }
        }
    }

    /// Set the extras cluster, allocating on first rare-attr write.
    /// Passing `None` clears and collapses to `None` if otherwise empty.
    #[inline]
    pub fn set_extras(&mut self, extras: Option<Box<str>>) {
        let extras = extras.map(ClusterText::from);
        match (&mut self.fat, extras) {
            (Some(fat), cluster) => {
                fat.extras = cluster;
                if fat.is_empty() {
                    self.fat = None;
                }
            }
            (None, Some(cluster)) => {
                self.fat = Some(Box::new(FatAttributes {
                    hyperlink: None,
                    extras: Some(cluster),
                    underline_style: None,
                    underline_color: None,
                }));
            }
            (None, None) => {
                // When: both `fat` and `extras` are absent, clearing extras needs no allocation or state change.
            }
        }
    }

    /// Set this cell's underline style. Passing [`UnderlineStyle::Single`]
    /// clears the explicit style because single is the default.
    #[inline]
    pub fn set_underline_style(&mut self, style: UnderlineStyle) {
        let style = (style != UnderlineStyle::Single).then_some(style);
        match (&mut self.fat, style) {
            (Some(fat), style) => {
                fat.underline_style = style;
                if fat.is_empty() {
                    self.fat = None;
                }
            }
            (None, Some(style)) => {
                self.fat = Some(Box::new(FatAttributes {
                    hyperlink: None,
                    extras: None,
                    underline_style: Some(style),
                    underline_color: None,
                }));
            }
            (None, None) => {
                // When: `fat` is absent and `style` is the implicit single default, no stored attribute is needed.
            }
        }
    }

    /// Set this cell's explicit underline colour. Passing `None` clears it
    /// and falls back to the cell foreground.
    #[inline]
    pub fn set_underline_color(&mut self, color: Option<Color>) {
        match (&mut self.fat, color) {
            (Some(fat), color) => {
                fat.underline_color = color;
                if fat.is_empty() {
                    self.fat = None;
                }
            }
            (None, Some(color)) => {
                self.fat = Some(Box::new(FatAttributes {
                    hyperlink: None,
                    extras: None,
                    underline_style: None,
                    underline_color: Some(color),
                }));
            }
            (None, None) => {
                // When: both `fat` and `color` are absent, clearing underline colour is already satisfied.
            }
        }
    }

    /// Append a zero-width character to this cell's cluster.
    pub fn push_extra(&mut self, character: char) {
        let fat = self.fat.get_or_insert_default();
        match &mut fat.extras {
            Some(cluster) => cluster.push(character),
            None => fat.extras = Some(ClusterText::from(character)),
        }
    }

    /// Become `plain` with `mark` as its only rare attribute, in the box this cell already owns.
    #[doc(hidden)]
    pub fn reuse_with_mark(&mut self, plain: &Self, mark: char) {
        let marks = FatAttributes { extras: Some(ClusterText::from(mark)), ..Default::default() };
        match &mut self.fat {
            Some(fat) => **fat = marks,
            None => self.fat = Some(Box::new(marks)),
        }
        (self.ch, self.fg, self.bg, self.flags) = (plain.ch, plain.fg, plain.bg, plain.flags);
    }

    /// Become `plain` with a link and an underline of its own, in the box this cell already owns.
    #[doc(hidden)]
    pub fn reuse_with_link(
        &mut self,
        plain: &Self,
        hyperlink: Option<HyperlinkId>,
        style: UnderlineStyle,
        underline_color: Option<Color>,
    ) {
        let underline_style = (style != UnderlineStyle::Single).then_some(style);
        let own = FatAttributes { hyperlink, extras: None, underline_style, underline_color };
        match &mut self.fat {
            Some(fat) if !own.is_empty() => **fat = own,
            fat => *fat = (!own.is_empty()).then(|| Box::new(own)),
        }
        (self.ch, self.fg, self.bg, self.flags) = (plain.ch, plain.fg, plain.bg, plain.flags);
    }

    /// Become a copy of `template`, in the box this cell already owns when both have one. A run of
    /// linked or underlined text over other such text then allocates nothing.
    #[doc(hidden)]
    #[inline]
    pub fn reuse_with(&mut self, template: &Self) {
        match (&mut self.fat, &template.fat) {
            (Some(own), Some(new)) if own.extras.is_none() && new.extras.is_none() => {
                // Neither has extras, so nothing is dropped or cloned and the rest is copied.
                own.hyperlink = new.hyperlink;
                own.underline_style = new.underline_style;
                own.underline_color = new.underline_color;
            }
            (Some(own), Some(new)) => **own = FatAttributes::clone(new),
            (own, new) => own.clone_from(new),
        }
        (self.ch, self.fg, self.bg, self.flags) =
            (template.ch, template.fg, template.bg, template.flags);
    }

    /// Heap bytes this cell owns for rare attributes: the box and any cluster text outside it.
    #[doc(hidden)]
    #[inline]
    pub fn rare_heap_bytes(&self) -> usize {
        self.fat.as_ref().map_or(0, |fat| {
            size_of::<FatAttributes>() + fat.extras.as_ref().map_or(0, ClusterText::heap_bytes)
        })
    }

    /// Internal: whether this cell has materialized its fat box.
    /// Used by tests asserting the no-alloc default path.
    #[doc(hidden)]
    #[inline]
    pub fn has_fat(&self) -> bool {
        self.fat.is_some()
    }
}

// Manual Serialize/Deserialize so on-disk format stays compatible with
// the pre-compact Cell layout (named fields: ch, fg, bg, flags,
// hyperlink, extras; newer underline fields are optional). External consumers and the existing
// serde_roundtrip test see no change.
mod cell_serde {
    use super::*;
    use serde::de::{MapAccess, Visitor};
    use serde::ser::SerializeStruct;
    use std::fmt;

    impl Serialize for Cell {
        fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
            let mut state = ser.serialize_struct("Cell", 8)?;
            state.serialize_field("ch", &self.ch)?;
            state.serialize_field("fg", &self.fg)?;
            state.serialize_field("bg", &self.bg)?;
            state.serialize_field("flags", &self.flags.bits())?;
            state.serialize_field("hyperlink", &self.hyperlink())?;
            state.serialize_field("extras", &self.extras())?;
            state.serialize_field(
                "underline_style",
                &self.fat.as_ref().and_then(|fat| fat.underline_style),
            )?;
            state.serialize_field("underline_color", &self.underline_color())?;
            state.end()
        }
    }

    impl<'de> Deserialize<'de> for Cell {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            #[derive(Deserialize)]
            #[serde(field_identifier, rename_all = "lowercase")]
            enum Field {
                #[serde(rename = "ch")]
                Character,
                Fg,
                Bg,
                Flags,
                Hyperlink,
                Extras,
                #[serde(rename = "underline_style")]
                UnderlineStyle,
                #[serde(rename = "underline_color")]
                UnderlineColor,
            }

            struct CellVisitor;
            impl<'de> Visitor<'de> for CellVisitor {
                type Value = Cell;
                fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                    formatter.write_str("struct Cell")
                }
                fn visit_map<V: MapAccess<'de>>(self, mut map: V) -> Result<Cell, V::Error> {
                    let mut character: Option<char> = None;
                    let mut fg: Option<Color> = None;
                    let mut bg: Option<Color> = None;
                    let mut flag_bits: Option<u16> = None;
                    let mut hyperlink: Option<Option<HyperlinkId>> = None;
                    let mut extras: Option<Option<String>> = None;
                    let mut underline_style: Option<Option<UnderlineStyle>> = None;
                    let mut underline_color: Option<Option<Color>> = None;
                    while let Some(key) = map.next_key()? {
                        match key {
                            Field::Character => character = Some(map.next_value()?),
                            Field::Fg => fg = Some(map.next_value()?),
                            Field::Bg => bg = Some(map.next_value()?),
                            Field::Flags => flag_bits = Some(map.next_value()?),
                            Field::Hyperlink => hyperlink = Some(map.next_value()?),
                            Field::Extras => extras = Some(map.next_value()?),
                            Field::UnderlineStyle => underline_style = Some(map.next_value()?),
                            Field::UnderlineColor => underline_color = Some(map.next_value()?),
                        }
                    }
                    let mut cell = Cell::plain(
                        character.ok_or_else(|| serde::de::Error::missing_field("ch"))?,
                        fg.unwrap_or_default(),
                        bg.unwrap_or_default(),
                        CellFlags::from_bits_truncate(flag_bits.unwrap_or(0)),
                    );
                    if let Some(Some(hyperlink_id)) = hyperlink {
                        cell.set_hyperlink(Some(hyperlink_id));
                    }
                    if let Some(Some(cluster)) = extras {
                        cell.set_extras(Some(cluster.into_boxed_str()));
                    }
                    if let Some(Some(style)) = underline_style {
                        cell.set_underline_style(style);
                    }
                    if let Some(Some(color)) = underline_color {
                        cell.set_underline_color(Some(color));
                    }
                    Ok(cell)
                }
            }
            deserializer.deserialize_struct(
                "Cell",
                &[
                    "ch",
                    "fg",
                    "bg",
                    "flags",
                    "hyperlink",
                    "extras",
                    "underline_style",
                    "underline_color",
                ],
                CellVisitor,
            )
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            ch: ' ',
            fg: Color::Default,
            bg: Color::Default,
            flags: CellFlags::empty(),
            fat: None,
        }
    }
}

#[cfg(test)]
#[path = "cell_tests.rs"]
mod cell_tests;
