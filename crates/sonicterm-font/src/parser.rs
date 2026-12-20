use crate::locator::{FontDataHandle, FontDataSource, FontOrigin};
use crate::rangeset::RangeSet;
use crate::shaper::GlyphInfo;
use config::{FontAttributes, FontStyle, FreeTypeLoadFlags, FreeTypeLoadTarget};
pub use config::{FontStretch, FontWeight};
use std::cmp::Ordering;
use std::sync::Mutex;

#[derive(Debug)]
pub enum MaybeShaped {
    Resolved(GlyphInfo),
    Unresolved { raw: String, slice_start: usize },
}

#[derive(Debug, Clone)]
pub struct FontPaletteInfo {
    pub name: String,
    pub palette_index: usize,
    pub usable_with_light_bg: bool,
    pub usable_with_dark_bg: bool,
}

/// Represents a parsed font
pub struct ParsedFont {
    names: Names,
    weight: FontWeight,
    stretch: FontStretch,
    style: FontStyle,
    cap_height: Option<f64>,
    pub handle: FontDataHandle,
    coverage: Mutex<RangeSet<u32>>,
    pub synthesize_italic: bool,
    pub synthesize_bold: bool,
    pub synthesize_dim: bool,
    pub assume_emoji_presentation: bool,
    /// Whether the face carries an OpenType `MATH` table.
    ///
    /// Math fonts draw to the em square rather than to a text advance, so
    /// their glyphs can overflow a terminal cell. Auto-fallback resolution
    /// demotes them behind text faces while retaining math-only coverage; a
    /// family the user names explicitly is still honored.
    pub is_math_font: bool,
    pub pixel_sizes: Vec<u16>,
    pub is_built_in_fallback: bool,
    pub palettes: Vec<FontPaletteInfo>,

    pub harfbuzz_features: Option<Vec<String>>,
    pub freetype_load_target: Option<FreeTypeLoadTarget>,
    pub freetype_render_target: Option<FreeTypeLoadTarget>,
    pub freetype_load_flags: Option<FreeTypeLoadFlags>,
    pub scale: Option<f64>,
}

impl std::fmt::Debug for ParsedFont {
    fn fmt(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
        fmt.debug_struct("ParsedFont")
            .field("names", &self.names)
            .field("weight", &self.weight)
            .field("stretch", &self.stretch)
            .field("style", &self.style)
            .field("handle", &self.handle)
            .field("cap_height", &self.cap_height)
            .field("synthesize_italic", &self.synthesize_italic)
            .field("synthesize_bold", &self.synthesize_bold)
            .field("synthesize_dim", &self.synthesize_dim)
            .field("assume_emoji_presentation", &self.assume_emoji_presentation)
            .field("pixel_sizes", &self.pixel_sizes)
            .field("harfbuzz_features", &self.harfbuzz_features)
            .field("freetype_load_target", &self.freetype_load_target)
            .field("freetype_render_target", &self.freetype_render_target)
            .field("freetype_load_flags", &self.freetype_load_flags)
            .field("scale", &self.scale)
            .finish()
    }
}

/// A test pause inside coverage computation, for the font at the given address only.
#[cfg(test)]
pub(crate) type CoveragePause = Option<(usize, std::sync::Arc<dyn Fn() + Send + Sync>)>;

/// The installed coverage pause; tests set it for one font they own.
#[cfg(test)]
pub(crate) static COVERAGE_PAUSE: Mutex<CoveragePause> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    /// Coverage computations made on this thread, so a test can count one request's.
    pub(crate) static COVERAGE_COMPUTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count a coverage computation on this thread, then run the coverage pause installed for `font`,
/// if any, outside every lock of `font`.
#[cfg(test)]
fn pause_coverage_for_test(font: &ParsedFont) {
    COVERAGE_COMPUTED.with(|count| count.set(count.get() + 1));
    let address = font as *const ParsedFont as usize;
    let hook = COVERAGE_PAUSE
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(paused, _)| *paused == address)
        .map(|(_, hook)| std::sync::Arc::clone(hook));
    if let Some(hook) = hook {
        hook();
    }
}

impl Clone for ParsedFont {
    fn clone(&self) -> Self {
        Self {
            names: self.names.clone(),
            weight: self.weight,
            stretch: self.stretch,
            style: self.style,
            synthesize_italic: self.synthesize_italic,
            synthesize_bold: self.synthesize_bold,
            synthesize_dim: self.synthesize_dim,
            assume_emoji_presentation: self.assume_emoji_presentation,
            is_math_font: self.is_math_font,
            handle: self.handle.clone(),
            cap_height: self.cap_height,
            coverage: Mutex::new(self.coverage.lock().unwrap().clone()),
            pixel_sizes: self.pixel_sizes.clone(),
            harfbuzz_features: self.harfbuzz_features.clone(),
            freetype_load_target: self.freetype_load_target,
            freetype_render_target: self.freetype_render_target,
            freetype_load_flags: self.freetype_load_flags,
            is_built_in_fallback: self.is_built_in_fallback,
            scale: self.scale,
            palettes: self.palettes.clone(),
        }
    }
}

impl Eq for ParsedFont {}

impl PartialEq for ParsedFont {
    fn eq(&self, rhs: &Self) -> bool {
        self.stretch == rhs.stretch
            && self.weight == rhs.weight
            && self.style == rhs.style
            && self.names == rhs.names
    }
}

impl Ord for ParsedFont {
    fn cmp(&self, rhs: &Self) -> Ordering {
        match self.names.family.cmp(&rhs.names.family) {
            ordering @ Ordering::Less | ordering @ Ordering::Greater => ordering,
            Ordering::Equal => match self.stretch.cmp(&rhs.stretch) {
                ordering @ Ordering::Less | ordering @ Ordering::Greater => ordering,
                Ordering::Equal => match self.weight.cmp(&rhs.weight) {
                    ordering @ Ordering::Less | ordering @ Ordering::Greater => ordering,
                    Ordering::Equal => match self.style.cmp(&rhs.style) {
                        ordering @ Ordering::Less | ordering @ Ordering::Greater => ordering,
                        Ordering::Equal => self.handle.cmp(&rhs.handle),
                    },
                },
            },
        }
    }
}

impl PartialOrd for ParsedFont {
    fn partial_cmp(&self, rhs: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(rhs))
    }
}

#[derive(Debug, PartialEq, Eq, Clone, PartialOrd, Ord)]
pub struct Names {
    pub full_name: String,
    pub family: String,
    pub sub_family: Option<String>,
    pub postscript_name: Option<String>,
    pub aliases: Vec<String>,
}

/// Returns the "best" name from a set of records.
/// Best is English from a MS entry if available, as freetype's
/// source claims that a number of Mac entries have somewhat
/// broken encodings.
fn best_name(records: &[crate::ftwrap::NameRecord]) -> String {
    let mut win = None;
    let mut uni = None;
    let mut apple = None;

    for rec in records {
        match rec.platform_id as u32 {
            freetype::TT_PLATFORM_APPLE_UNICODE | freetype::TT_PLATFORM_ISO => {
                uni.replace(rec);
            }
            freetype::TT_PLATFORM_MACINTOSH => {
                apple.replace(rec);
            }
            freetype::TT_PLATFORM_MICROSOFT => {
                // When: `platform_id` is Microsoft, prefer an English Windows name when present.
                let is_english = (rec.language_id & 0x3ff) == 0x9;
                if is_english {
                    // When: `is_english` is true, return this preferred Microsoft record.
                    return rec.name.clone();
                }
                win.replace(rec);
            }
            _ => {
                // When: `platform_id` is unsupported, exclude this record from fallback choices.
            }
        }
    }

    if let Some(rec) = apple {
        // When: `apple` is `Some` after no English Microsoft return, use that record.
        return rec.name.clone();
    }
    if let Some(rec) = win {
        // When: `win` is `Some` after `apple` was `None`, use the Microsoft fallback.
        return rec.name.clone();
    }
    if let Some(rec) = uni {
        // When: `uni` is `Some` after `apple` and `win` were `None`, use that fallback.
        return rec.name.clone();
    }
    records[0].name.clone()
}

/// Return a single name from a table.
/// The list of ids are tried in order: the first id with corresponding
/// names is taken, and the "best" of those names is returned.
fn name_from_table(
    names: &std::collections::HashMap<u32, Vec<crate::ftwrap::NameRecord>>,
    ids: &[u32],
) -> Option<String> {
    for id in ids {
        if let Some(name_list) = names.get(id).filter(|records| !records.is_empty()) {
            // When: `names.get(id).filter(...)` is `Some`, return this ID's best name.
            return Some(best_name(name_list));
        }
    }
    None
}

/// A face's SFNT name records grouped by name ID, for resolving CPAL palette and palette-entry labels.
/// A CPAL label is a name ID (normally 256 or above), never a position in the name table.
/// The name table is read lazily, on the first label that needs it, so a palette query whose CPAL table
/// carries no labels never decodes it.
pub(crate) struct NameIdLabels<Source> {
    /// Reads the face's records in name-table order; taken by the first real lookup.
    source: std::cell::Cell<Option<Source>>,
    /// Records keyed by their own name ID, each list in name-table order, once read.
    by_id: std::cell::OnceCell<std::collections::HashMap<u32, Vec<crate::ftwrap::NameRecord>>>,
}

/// CPAL's "no label" value: never a name ID, whatever the name table holds.
pub(crate) const CPAL_NO_LABEL: u16 = 0xFFFF;

impl<Source: FnOnce() -> Vec<crate::ftwrap::NameRecord>> NameIdLabels<Source> {
    /// Labels resolved from the records `source` reads, at most once and only when a label needs them.
    pub(crate) fn lazy(source: Source) -> Self {
        Self { source: std::cell::Cell::new(Some(source)), by_id: std::cell::OnceCell::new() }
    }

    /// The label for `name_id`, chosen among its records by the font-name language rule (`best_name`). The
    /// CPAL "no label" value 0xFFFF and an ID with no record are an empty name.
    pub(crate) fn label(&self, name_id: u16) -> String {
        if name_id == CPAL_NO_LABEL {
            // When: `name_id` is CPAL_NO_LABEL, there is no label, and the name table is not read for it.
            return String::new();
        }
        let by_id = self.by_id.get_or_init(|| {
            let mut by_id = std::collections::HashMap::<u32, Vec<_>>::new();
            for record in self.source.take().map(|source| source()).unwrap_or_default() {
                by_id.entry(u32::from(record.name_id)).or_default().push(record);
            }
            by_id
        });
        name_from_table(by_id, &[u32::from(name_id)]).unwrap_or_default()
    }
}

/// Returns the sorted, deduplicated set of names across the list of ids
fn names_from_table(
    names: &std::collections::HashMap<u32, Vec<crate::ftwrap::NameRecord>>,
    ids: &[u32],
) -> Vec<String> {
    let mut result = vec![];

    for id in ids {
        if let Some(name_list) = names.get(id) {
            for rec in name_list {
                result.push(rec.name.clone());
            }
        }
    }
    result.sort();
    result.dedup();
    result
}

impl Names {
    /// Builds canonical names and aliases from a FreeType face's decoded SFNT name table.
    pub fn from_ft_face(face: &crate::ftwrap::Face) -> Names {
        // We don't simply use the freetype functions to retrieve names,
        // as freetype has a limited set of encodings that it supports.
        // We process the name table for ourselves to increase our chances
        // of returning a good version of the name: freetype returns
        // `?????` for some names.
        let names = face.get_sfnt_names();

        let family = name_from_table(
            &names,
            &[freetype::TT_NAME_ID_TYPOGRAPHIC_FAMILY, freetype::TT_NAME_ID_FONT_FAMILY],
        )
        .unwrap_or_else(|| face.family_name());

        let sub_family = name_from_table(
            &names,
            &[freetype::TT_NAME_ID_TYPOGRAPHIC_SUBFAMILY, freetype::TT_NAME_ID_FONT_SUBFAMILY],
        )
        .unwrap_or_else(|| face.style_name());

        let postscript_name = name_from_table(&names, &[freetype::TT_NAME_ID_PS_NAME])
            .unwrap_or_else(|| face.postscript_name());

        let full_name = if sub_family.is_empty() {
            family.to_string()
        } else {
            // When: `sub_family.is_empty()` is false, include it in the full display name.
            format!("{} {}", family, sub_family)
        };

        let mut aliases = names_from_table(
            &names,
            &[freetype::TT_NAME_ID_TYPOGRAPHIC_FAMILY, freetype::TT_NAME_ID_FONT_FAMILY],
        );
        aliases.retain(|alias| *alias != full_name && *alias != family);

        Names {
            full_name,
            family,
            sub_family: Some(sub_family),
            postscript_name: Some(postscript_name),
            aliases,
        }
    }
}

impl ParsedFont {
    /// Opens and parses the face identified by a locator handle.
    pub fn from_locator(handle: &FontDataHandle) -> anyhow::Result<Self> {
        let lib = crate::ftwrap::Library::new()?;
        let face = lib.face_from_locator(handle)?;
        Self::from_face(&face, handle.clone())
    }

    /// Formats this font's aliases for diagnostic output.
    pub fn aka(&self) -> String {
        if self.names.aliases.is_empty() {
            String::new()
        } else {
            // When: aliases are present, join them into the diagnostic AKA prefix.
            format!("(AKA: {}) ", self.names.aliases.join(", "))
        }
    }

    /// Formats this parsed font as a single WezTerm-style Lua font expression.
    pub fn lua_name(&self) -> String {
        format!(
            "wezterm.font(\"{}\", {{weight={}, stretch=\"{}\", style=\"{}\"}})",
            self.names.family, self.weight, self.stretch, self.style
        )
    }

    /// Formats resolved font handles as a diagnostic Lua fallback expression.
    pub fn lua_fallback(handles: &[Self]) -> String {
        let mut code = "wezterm.font_with_fallback({\n".to_string();

        for font in handles {
            code.push_str(&format!("  -- {}\n", font.handle.diagnostic_string()));
            if font.synthesize_italic {
                code.push_str("  -- Will synthesize italics\n");
            }
            if font.synthesize_bold {
                code.push_str("  -- Will synthesize bold\n");
            } else if font.synthesize_dim {
                // When: `font.synthesize_bold` is false and `font.synthesize_dim` is true.
                code.push_str("  -- Will synthesize dim\n");
            }
            if font.assume_emoji_presentation {
                code.push_str("  -- Assumed to have Emoji Presentation\n");
            }
            if !font.pixel_sizes.is_empty() {
                code.push_str(&format!("  -- Pixel sizes: {:?}\n", font.pixel_sizes));
            }
            if !font.palettes.is_empty() {
                for pal in &font.palettes {
                    let mut info = format!("  -- Palette: {} {}", pal.palette_index, pal.name);
                    if pal.usable_with_light_bg {
                        info.push_str(" (with light bg)");
                    }
                    if pal.usable_with_dark_bg {
                        info.push_str(" (with dark bg)");
                    }
                    info.push('\n');
                    code.push_str(&info);
                }
            }
            for aka in &font.names.aliases {
                code.push_str(&format!("  -- AKA: \"{}\"\n", aka));
            }

            if font.weight == FontWeight::REGULAR
                && font.stretch == FontStretch::Normal
                && font.style == FontStyle::Normal
                && font.freetype_render_target.is_none()
                && font.freetype_load_target.is_none()
                && font.freetype_load_flags.is_none()
                && font.harfbuzz_features.is_none()
                && font.scale.is_none()
            {
                code.push_str(&format!("  \"{}\",\n", font.names.family));
            } else {
                // When: `weight == REGULAR && stretch == Normal && style == Normal &&`
                // every optional override `is_none()` is false, emit a Lua table.
                code.push_str(&format!("  {{family=\"{}\"", font.names.family));
                if font.weight != FontWeight::REGULAR {
                    code.push_str(&format!(", weight={}", font.weight));
                }
                if font.stretch != FontStretch::Normal {
                    code.push_str(&format!(", stretch=\"{}\"", font.stretch));
                }
                if font.style != FontStyle::Normal {
                    code.push_str(&format!(", style=\"{}\"", font.style));
                }
                if let Some(scale) = font.scale {
                    code.push_str(&format!(", scale={}", scale));
                }
                if let Some(item) = font.freetype_load_flags {
                    code.push_str(&format!(", freetype_load_flags=\"{}\"", item));
                }
                if let Some(item) = font.freetype_load_target {
                    code.push_str(&format!(", freetype_load_target=\"{:?}\"", item));
                }
                if let Some(item) = font.freetype_render_target {
                    code.push_str(&format!(", freetype_render_target=\"{:?}\"", item));
                }
                if let Some(feat) = &font.harfbuzz_features {
                    code.push_str(", harfbuzz_features={");
                    for (idx, feature) in feat.iter().enumerate() {
                        if idx > 0 {
                            code.push_str(", ");
                        }
                        code.push('"');
                        code.push_str(feature);
                        code.push('"');
                    }
                    code.push('}');
                }
                code.push_str("},\n")
            }
            code.push('\n');
        }
        code.push_str("})");
        code
    }

    /// Parses names, metrics, capabilities, and style metadata from an open FreeType face.
    pub fn from_face(face: &crate::ftwrap::Face, handle: FontDataHandle) -> anyhow::Result<Self> {
        let style = if face.italic() { FontStyle::Italic } else { FontStyle::Normal };
        let (ot_weight, width) = face.weight_and_width();
        let weight = FontWeight::from_opentype_weight(ot_weight);
        let stretch = FontStretch::from_opentype_stretch(width);
        let cap_height = face.cap_height();
        let pixel_sizes = face.pixel_sizes();

        let palettes = match face.get_palette_data() {
            Ok(info) => info
                .palettes
                .iter()
                .map(|palette| FontPaletteInfo {
                    name: palette.name.to_string(),
                    palette_index: palette.palette_index,
                    usable_with_light_bg: (palette.flags
                        & crate::ftwrap::FT_PALETTE_FOR_LIGHT_BACKGROUND as u16)
                        != 0,
                    usable_with_dark_bg: (palette.flags
                        & crate::ftwrap::FT_PALETTE_FOR_DARK_BACKGROUND as u16)
                        != 0,
                })
                .collect(),
            Err(_) => vec![],
        };

        let has_svg =
            // SAFETY: `face.face` is a live pointer to an initialized FreeType face record;
            // reading `face_flags` does not outlive the wrapper borrow.
            unsafe { (((*face.face).face_flags as u32) & crate::ftwrap::FT_FACE_FLAG_SVG) != 0 };

        if has_svg && config::configuration().ignore_svg_fonts {
            anyhow::bail!("skipping svg font because ignore_svg_fonts=true");
        }

        let has_color =
            // SAFETY: `face.face` is a live pointer to an initialized FreeType face record;
            // reading `face_flags` does not outlive the wrapper borrow.
            unsafe { (((*face.face).face_flags as u32) & crate::ftwrap::FT_FACE_FLAG_COLOR) != 0 };
        let assume_emoji_presentation = has_color;
        let is_math_font = face.has_math_table();

        let names = Names::from_ft_face(face);
        // Objectively gross, but freetype's italic property is very coarse grained.
        // fontconfig resorts to name matching, so we do too :-/
        let style = match style {
            FontStyle::Normal => {
                let lower = names.full_name.to_lowercase();
                if lower.contains("italic") || lower.contains("kursiv") {
                    FontStyle::Italic
                } else if lower.contains("oblique") {
                    // When: no italic label matched but the name contains `oblique`, correct it.
                    FontStyle::Oblique
                } else {
                    // When: the normal face name contains no italic or oblique label, keep normal.
                    FontStyle::Normal
                }
            }
            FontStyle::Italic => {
                let lower = names.full_name.to_lowercase();
                if lower.contains("oblique") {
                    FontStyle::Oblique
                } else {
                    // When: `lower.contains("oblique")` is false, retain italic style.
                    FontStyle::Italic
                }
            }
            // Currently "impossible" because freetype only knows italic or normal
            FontStyle::Oblique => FontStyle::Oblique,
        };

        let weight = match weight {
            FontWeight::REGULAR => {
                // When: OpenType reports regular weight, refine it from ordered name labels.
                let lower = names.full_name.to_lowercase();
                let mut weight = weight;
                for (label, candidate) in &[
                    ("extrablack", FontWeight::EXTRABLACK),
                    // must match after other black variants
                    ("black", FontWeight::BLACK),
                    ("extrabold", FontWeight::EXTRABOLD),
                    ("demibold", FontWeight::DEMIBOLD),
                    // must match after other bold variants
                    ("bold", FontWeight::BOLD),
                    ("medium", FontWeight::MEDIUM),
                    ("book", FontWeight::BOOK),
                    ("demilight", FontWeight::DEMILIGHT),
                    ("extralight", FontWeight::EXTRALIGHT),
                    // must match after other light variants
                    ("light", FontWeight::LIGHT),
                    ("thin", FontWeight::THIN),
                ] {
                    if lower.contains(label) {
                        // When: `lower.contains(label)` is true, use this first ordered weight label.
                        weight = *candidate;
                        break;
                    }
                }
                weight
            }
            weight => weight,
        };

        let stretch = match stretch {
            FontStretch::Normal => {
                // When: OpenType reports normal stretch, refine it from ordered name labels.
                let lower = names.full_name.to_lowercase();
                let mut stretch = stretch;
                for (label, value) in &[
                    ("ultracondensed", FontStretch::UltraCondensed),
                    ("extracondensed", FontStretch::ExtraCondensed),
                    ("semicondensed", FontStretch::SemiCondensed),
                    // must match after other condensed variants
                    ("condensed", FontStretch::Condensed),
                    ("semiexpanded", FontStretch::SemiExpanded),
                    ("extraexpanded", FontStretch::ExtraExpanded),
                    ("ultraexpanded", FontStretch::UltraExpanded),
                    // must match after other expanded variants
                    ("expanded", FontStretch::Expanded),
                ] {
                    if lower.contains(label) {
                        // When: `lower.contains(label)` is true, use this first ordered stretch label.
                        stretch = *value;
                        break;
                    }
                }

                stretch
            }
            stretch => stretch,
        };

        Ok(Self {
            names,
            weight,
            stretch,
            style,
            synthesize_italic: false,
            synthesize_bold: false,
            synthesize_dim: false,
            is_built_in_fallback: false,
            assume_emoji_presentation,
            is_math_font,
            handle,
            coverage: Mutex::new(RangeSet::new()),
            cap_height,
            pixel_sizes,
            harfbuzz_features: None,
            freetype_render_target: None,
            freetype_load_target: None,
            freetype_load_flags: None,
            scale: None,
            palettes,
        })
    }

    /// Computes the intersection of the wanted set of codepoints with
    /// the set of codepoints covered by this font entry.
    /// Computes the codepoint coverage for this font entry if we haven't
    /// already done so.
    ///
    /// The coverage lock is held only to read or store the set, never while the face is loaded
    /// and its cmap walked, so cloning this font (as a frame resolving a style does) never waits
    /// for a fallback worker computing coverage. Two threads may compute it at once; the first
    /// stored set wins.
    pub fn coverage_intersection(&self, wanted: &RangeSet<u32>) -> anyhow::Result<RangeSet<u32>> {
        {
            let cov = self.coverage.lock().unwrap();
            if !cov.is_empty() {
                // When: `!cov.is_empty()`, coverage was computed before, so it is only intersected.
                return Ok(wanted.intersection(&cov));
            }
        }
        #[cfg(test)]
        pause_coverage_for_test(self);
        let start = std::time::Instant::now();
        let lib = crate::ftwrap::Library::new()?;
        let face = lib.face_from_locator(&self.handle)?;
        let computed = face.compute_coverage();
        let elapsed = start.elapsed();
        metrics::histogram!("font.compute.codepoint.coverage").record(elapsed);
        log::debug!("{} codepoint coverage computed in {:?}", self.names.full_name, elapsed);
        let mut cov = self.coverage.lock().unwrap();
        // Another thread may have stored coverage meanwhile; either set is the same face's.
        if cov.is_empty() {
            *cov = computed;
        }
        Ok(wanted.intersection(&cov))
    }

    /// Returns the canonical names and aliases parsed for this font.
    pub fn names(&self) -> &Names {
        &self.names
    }

    /// Returns the parsed or name-refined font weight.
    pub fn weight(&self) -> FontWeight {
        self.weight
    }

    /// Returns the parsed or name-refined font stretch.
    pub fn stretch(&self) -> FontStretch {
        self.stretch
    }

    /// Returns the parsed or name-refined font style.
    pub fn style(&self) -> FontStyle {
        self.style
    }

    /// Reports whether a requested family matches this font's origin, names, or path.
    pub fn matches_name(&self, attr: &FontAttributes) -> bool {
        if matches!(
            &self.handle.origin,
            FontOrigin::FontConfigMatch(requested) if requested == &attr.family
        ) {
            // When: `matches!(origin, FontConfigMatch(requested) if requested == family)` is true.
            return true;
        }
        if attr.family == self.names.family {
            // When: `attr.family == self.names.family`, accept the canonical family match.
            return true;
        }
        if let Some(path) = self.handle.path_str() {
            // When: `self.handle.path_str()` is `Some`, compare the explicit path.
            if attr.family == path {
                // When: `attr.family == path`, the request directly names this font file.
                return true;
            }
        }
        self.matches_full_or_ps_name(attr) || self.matches_alias(attr)
    }

    /// Reports whether a requested family equals any parsed family alias.
    pub fn matches_alias(&self, attr: &FontAttributes) -> bool {
        for alias in &self.names.aliases {
            if *alias == attr.family {
                // When: an alias equals the requested family, accept the font.
                return true;
            }
        }
        false
    }

    /// Reports whether a requested family equals the full or PostScript name.
    pub fn matches_full_or_ps_name(&self, attr: &FontAttributes) -> bool {
        if attr.family == self.names.full_name {
            // When: `attr.family == self.names.full_name`, accept the full-name match.
            return true;
        }
        if let Some(postscript_name) = self.names.postscript_name.as_ref() {
            // When: `postscript_name.as_ref()` is `Some`, compare that name.
            if attr.family == *postscript_name {
                // When: `attr.family == *postscript_name`, accept the PostScript-name match.
                return true;
            }
        }
        false
    }

    /// Perform CSS Fonts Level 3 font matching.
    /// This implementation is derived from the `find_best_match` function
    /// in the font-kit crate which is
    /// Copyright © 2018 The Pathfinder Project Developers.
    /// <https://drafts.csswg.org/css-fonts-3/#font-style-matching> says
    pub fn best_matching_index<P: std::ops::Deref<Target = Self> + std::fmt::Debug>(
        attr: &FontAttributes,
        fonts: &[P],
        pixel_size: u16,
    ) -> Option<usize> {
        if fonts.is_empty() {
            // When: `fonts.is_empty()` is true, no candidate index can be selected.
            return None;
        }

        let mut candidates: Vec<usize> = (0..fonts.len()).collect();

        // First, filter by stretch
        let stretch_value = attr.stretch.to_opentype_stretch();
        let stretch = if candidates.iter().any(|&idx| fonts[idx].stretch == attr.stretch) {
            attr.stretch
        } else if attr.stretch <= FontStretch::Normal {
            // When: no exact stretch exists and `attr.stretch <= Normal`, prefer narrower.
            // Find the closest stretch, looking at narrower first before looking at wider candidates
            match candidates
                .iter()
                .filter(|&&idx| fonts[idx].stretch < attr.stretch)
                .min_by_key(|&&idx| stretch_value - fonts[idx].stretch.to_opentype_stretch())
            {
                Some(&idx) => fonts[idx].stretch,
                None => {
                    let idx = *candidates.iter().min_by_key(|&&idx| {
                        fonts[idx].stretch.to_opentype_stretch() - stretch_value
                    })?;
                    fonts[idx].stretch
                }
            }
        } else {
            // When: no exact stretch exists and the request is wider than normal, prefer wider.
            // Look at wider values, then narrower values
            match candidates
                .iter()
                .filter(|&&idx| fonts[idx].stretch > attr.stretch)
                .min_by_key(|&&idx| fonts[idx].stretch.to_opentype_stretch() - stretch_value)
            {
                Some(&idx) => fonts[idx].stretch,
                None => {
                    let idx = *candidates.iter().min_by_key(|&&idx| {
                        stretch_value - fonts[idx].stretch.to_opentype_stretch()
                    })?;
                    fonts[idx].stretch
                }
            }
        };

        // Reduce to matching stretches
        candidates.retain(|&idx| fonts[idx].stretch == stretch);

        // Now match style: italics.
        let styles = match attr.style {
            FontStyle::Normal => [FontStyle::Normal, FontStyle::Italic, FontStyle::Oblique],
            FontStyle::Italic => [FontStyle::Italic, FontStyle::Oblique, FontStyle::Normal],
            FontStyle::Oblique => [FontStyle::Oblique, FontStyle::Italic, FontStyle::Normal],
        };
        let style = *styles
            .iter()
            .find(|&&style| candidates.iter().any(|&idx| fonts[idx].style == style))?;

        // Reduce to matching italics
        candidates.retain(|&idx| fonts[idx].style == style);

        // And now match by font weight
        let query_weight = attr.weight.to_opentype_weight();
        let weight = if candidates.iter().any(|&idx| fonts[idx].weight == attr.weight) {
            // Exact match for the requested weight
            attr.weight
        } else if attr.weight == FontWeight::REGULAR
            && candidates.iter().any(|&idx| fonts[idx].weight == FontWeight::MEDIUM)
        {
            // When: the regular/medium availability predicate is true, choose medium first.
            // CSS Fonts says that if weight 400 is unavailable, look at weight 500 first.
            FontWeight::MEDIUM
        } else if attr.weight == FontWeight::MEDIUM
            && candidates.iter().any(|&idx| fonts[idx].weight == FontWeight::REGULAR)
        {
            // When: `attr.weight == MEDIUM` and a regular candidate exists, choose regular.
            // Similarly, look at regular before medium when medium is unavailable.
            FontWeight::REGULAR
        } else if attr.weight <= FontWeight::MEDIUM {
            // When: no exact/special-case weight matches and the request is medium or lighter.
            // Find best lighter weight, else best heavier weight
            match candidates
                .iter()
                .filter(|&&idx| fonts[idx].weight <= attr.weight)
                .min_by_key(|&&idx| query_weight - fonts[idx].weight.to_opentype_weight())
            {
                Some(&idx) => fonts[idx].weight,
                None => {
                    let idx = *candidates.iter().min_by_key(|&&idx| {
                        fonts[idx].weight.to_opentype_weight() - query_weight
                    })?;
                    fonts[idx].weight
                }
            }
        } else {
            // When: no exact match exists and the requested weight is heavier than medium.
            // Find best heavier weight, else best lighter weight
            match candidates
                .iter()
                .filter(|&&idx| fonts[idx].weight >= attr.weight)
                .min_by_key(|&&idx| fonts[idx].weight.to_opentype_weight() - query_weight)
            {
                Some(&idx) => fonts[idx].weight,
                None => {
                    let idx = *candidates.iter().min_by_key(|&&idx| {
                        query_weight - fonts[idx].weight.to_opentype_weight()
                    })?;
                    fonts[idx].weight
                }
            }
        };

        // Reduce to matching weight
        candidates.retain(|&idx| fonts[idx].weight == weight);

        // Check for best matching pixel strike, but only if all
        // candidates have pixel strikes
        if candidates.iter().all(|&idx| !fonts[idx].pixel_sizes.is_empty()) {
            // When: `candidates.iter().all(|idx| !pixel_sizes.is_empty())` is true,
            // compare each candidate's nearest strike distance.
            if let Some((_distance, idx)) = candidates
                .iter()
                .map(|&idx| {
                    let distance = fonts[idx]
                        .pixel_sizes
                        .iter()
                        .map(|&size| ((pixel_size as i32) - (size as i32)).abs())
                        .min()
                        .unwrap_or(i32::MAX);
                    (distance, idx)
                })
                .min()
            {
                // When: `.min()` returns `Some`, select its nearest-strike candidate.
                return Some(idx);
            }
        }

        // The first one in this set is our best match
        candidates.into_iter().next()
    }

    /// Selects and removes the best matching font, then applies requested synthesis.
    pub fn best_match(
        attr: &FontAttributes,
        pixel_size: u16,
        mut fonts: Vec<Self>,
    ) -> Option<Self> {
        let refs: Vec<&Self> = fonts.iter().collect();
        let idx = Self::best_matching_index(attr, &refs, pixel_size)?;
        fonts.drain(idx..=idx).next().map(|font| font.synthesize(attr))
    }

    /// Update self to reflect whether the rasterizer might need to synthesize
    /// italic for this font.
    pub fn synthesize(mut self, attr: &FontAttributes) -> Self {
        self.harfbuzz_features = attr.harfbuzz_features.clone();
        self.freetype_render_target = attr.freetype_render_target;
        self.freetype_load_target = attr.freetype_load_target;
        self.freetype_load_flags = attr.freetype_load_flags;
        self.scale = attr.scale.map(|scale| *scale);

        self.synthesize_italic = self.style == FontStyle::Normal && attr.style != FontStyle::Normal;
        self.synthesize_bold = attr.weight >= FontWeight::DEMIBOLD
            && attr.weight > self.weight
            && self.weight <= FontWeight::REGULAR;
        self.synthesize_dim = attr.weight < FontWeight::REGULAR
            && attr.weight < self.weight
            && self.weight >= FontWeight::REGULAR;

        match attr.assume_emoji_presentation {
            Some(assume) => {
                self.assume_emoji_presentation = assume;
            }
            None => {
                // If they explicitly list an emoji font, assume that they
                // want it to be used for emoji presentation.
                // We match on "moji" rather than "emoji" as there are
                // emoji fonts that are moji rather than emoji :-/
                // This heuristic is awful, TBH.
                if !self.is_built_in_fallback
                    && !attr.is_synthetic
                    && self.names.full_name.to_lowercase().contains("moji")
                {
                    self.assume_emoji_presentation = true;
                }
            }
        }

        self
    }
}

/// Parses a font source and returns its best face for the requested attributes.
pub fn best_matching_font(
    source: &FontDataSource,
    font_attr: &FontAttributes,
    origin: FontOrigin,
    pixel_size: u16,
) -> anyhow::Result<Option<ParsedFont>> {
    let mut font_info = vec![];
    parse_and_collect_font_info(source, &mut font_info, origin)?;
    font_info.retain(|font| font.matches_name(font_attr));
    Ok(ParsedFont::best_match(font_attr, pixel_size, font_info))
}

pub(crate) fn parse_and_collect_font_info(
    source: &FontDataSource,
    font_info: &mut Vec<ParsedFont>,
    origin: FontOrigin,
) -> anyhow::Result<()> {
    let lib = crate::ftwrap::Library::new()?;
    let num_faces = lib.query_num_faces(source)?;

    fn load_one(
        lib: &crate::ftwrap::Library,
        source: &FontDataSource,
        index: u32,
        font_info: &mut Vec<ParsedFont>,
        origin: &FontOrigin,
    ) -> anyhow::Result<()> {
        let locator = FontDataHandle {
            source: source.clone(),
            index,
            variation: 0,
            origin: origin.clone(),
            coverage: None,
        };

        let face = lib.face_from_locator(&locator)?;
        let flags =
            // SAFETY: face owns a live FreeType record for the duration of this flag read.
            unsafe { (*face.face).face_flags as u32 };
        if flags & crate::ftwrap::FT_FACE_FLAG_MULTIPLE_MASTERS == 0 {
            // A static face is already the base instance, so parse it without reopening.
            font_info.push(ParsedFont::from_face(&face, locator)?);
        } else if let Ok(variations) = face.variations() {
            // When: variations succeeds, keep the named instances in FreeType order.
            font_info.extend(variations);
        } else {
            // When: variations fails, reopen the base rather than trust a partial instance reset.
            font_info.push(ParsedFont::from_locator(&locator)?);
        }
        Ok(())
    }

    for index in 0..num_faces {
        if let Err(err) = load_one(&lib, source, index, font_info, &origin) {
            log::trace!("error while parsing {:?} index {}: {}", source, index, err);
        }
    }

    Ok(())
}

#[cfg(test)]
#[path = "parser_tests.rs"]
mod parser_tests;
