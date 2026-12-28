use crate::parser::ParsedFont;
use crate::shaper::{FallbackIdx, FontMetrics, FontShaper, GlyphInfo, PresentationWidth};
use crate::units::*;
use crate::{ftwrap, hbwrap as harfbuzz};
use crate::{Direction, Presentation};
use anyhow::{anyhow, Context};
use config::ConfigHandle;
use log::error;
use ordered_float::NotNan;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Changing these will switch to using harfbuzz's opentype functions.
// There's something awry with our integration in that mode: the advances
// aren't equivalent to its freetype functions and this manifests most
// prominently in proportional fonts as well as with fonts with bitmap
// strikes.
// Until we get to the bottom of this, these are compile-time rather
// than runtime configs.
const USE_OT_FUNCS: bool = false;
const USE_OT_FACE: bool = false;

#[derive(Clone, Debug)]
struct Info {
    cluster: usize,
    len: usize,
    codepoint: harfbuzz::hb_codepoint_t,
    x_advance: harfbuzz::hb_position_t,
    y_advance: harfbuzz::hb_position_t,
    x_offset: harfbuzz::hb_position_t,
    y_offset: harfbuzz::hb_position_t,
}

impl Info {
    /// One glyph as the shaper reported it, covering the single byte its cluster starts at.
    fn new(info: &harfbuzz::hb_glyph_info_t, position: &harfbuzz::hb_glyph_position_t) -> Self {
        Self {
            cluster: info.cluster as usize,
            len: 1,
            codepoint: info.codepoint,
            x_advance: position.x_advance,
            y_advance: position.y_advance,
            x_offset: position.x_offset,
            y_offset: position.y_offset,
        }
    }
}

/// Whether the shaper gave every byte of `range` one glyph of its own, in order, and all of those
/// bytes are printable ASCII. The glyphs decide this, not the text: a ligature, a missing glyph or
/// a reordered cluster in ASCII text fails it, and that text needs the general cluster handling.
fn is_one_glyph_per_byte(
    infos: &[harfbuzz::hb_glyph_info_t],
    positions: &[harfbuzz::hb_glyph_position_t],
    text: &str,
    range: &Range<usize>,
) -> bool {
    #[cfg(test)]
    if GENERAL_PATH_ONLY.get() {
        // When: GENERAL_PATH_ONLY is set, a test wants the result it compares the direct one with.
        return false;
    }
    infos.len() == range.len()
        && positions.len() == range.len()
        && text.as_bytes()[range.clone()].iter().all(|byte| matches!(byte, b' '..=b'~'))
        && infos
            .iter()
            .zip(range.clone())
            .all(|(info, start)| info.codepoint != 0 && info.cluster as usize == start)
}

fn get_only_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first_char = chars.next()?;
    if chars.next().is_some() {
        None
    } else {
        // When: chars yielded nothing further, so this cluster is a single
        // scalar and can take the lone-char shortcut.
        Some(first_char)
    }
}

fn make_glyphinfo(text: &str, num_cells: u8, font_idx: usize, info: &Info) -> GlyphInfo {
    let is_space = text == " ";
    let only_char = get_only_char(text);
    GlyphInfo {
        #[cfg(any(debug_assertions, test))]
        text: text.into(),
        only_char,
        is_space,
        num_cells,
        font_idx,
        glyph_pos: info.codepoint,
        cluster: info.cluster as u32,
        x_advance: PixelLength::new(f64::from(info.x_advance) / 64.0),
        y_advance: PixelLength::new(f64::from(info.y_advance) / 64.0),
        x_offset: PixelLength::new(f64::from(info.x_offset) / 64.0),
        y_offset: PixelLength::new(f64::from(info.y_offset) / 64.0),
    }
}

// A synthetic replacement has its own byte offsets, but the renderer must still
// address it through the source cluster and occupy the source cluster's cells.
fn restore_replacement_cluster(glyphs: &mut [GlyphInfo], source_start: usize, source_cells: u8) {
    let total_advance: f64 = glyphs.iter().map(|glyph| glyph.x_advance.get()).sum();
    let last = glyphs.len().saturating_sub(1);
    let mut remaining_cells = source_cells;

    for (index, glyph) in glyphs.iter_mut().enumerate() {
        glyph.cluster = source_start as u32;
        let cells = if index == last {
            // The final glyph receives every unassigned source cell so rounding
            // cannot shrink the replacement cluster.
            remaining_cells
        } else if total_advance == 0.0 {
            // When: total_advance is zero, advance weights cannot divide the
            // source span, so reserve at most one cell for this non-final glyph.
            1.min(remaining_cells)
        } else {
            // When: total_advance is non-zero, divide the source span by each
            // replacement glyph's relative advance without exceeding the remainder.
            ((f64::from(source_cells) * glyph.x_advance.get() / total_advance).ceil() as u8)
                .min(remaining_cells)
        };
        glyph.num_cells = cells;
        remaining_cells = remaining_cells.saturating_sub(cells);
    }
}

#[path = "harfbuzz_slots.rs"]
mod slots;
pub(super) use slots::set_attempt;

struct FontPair {
    serial: u64,
    load: slots::Load,
    face: ftwrap::Face,
    font: RefCell<harfbuzz::Font>,
    shaped_any: bool,
    presentation: Presentation,
    features: Vec<harfbuzz::hb_feature_t>,
    last_size_and_dpi: RefCell<Option<(f64, u32)>>,
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
struct MetricsKey {
    font_idx: usize,
    size: NotNan<f64>,
    dpi: u32,
}

pub struct HarfbuzzShaper {
    handles: Vec<ParsedFont>,
    // One allocation identifies this immutable chain and its configuration, even if the shaper moves.
    fonts: Rc<[RefCell<Option<FontPair>>]>,
    next_serial: Cell<u64>,
    /// Handles below this index are the configured chain, whose opened faces stay resident;
    /// handles at or above it were appended by fallback discovery.
    configured_handle_count: usize,
    lib: ftwrap::Library,
    metrics: RefCell<HashMap<MetricsKey, FontMetrics>>,
    features: Vec<harfbuzz::hb_feature_t>,
    lang: harfbuzz::hb_language_t,
}

/// Add every character of `text` to `no_glyphs`, unless the list already ends with it.
///
/// Each unresolved range of a text reports the whole text; adding it for each one would grow the
/// list with the square of the text's length.
fn record_missing_text(no_glyphs: &mut Vec<char>, text: &str) {
    let mut recorded = no_glyphs.iter().rev();
    if !text.chars().rev().all(|character| recorded.next() == Some(&character)) {
        no_glyphs.extend(text.chars());
    }
}

/// Make a string holding a set of unicode replacement
/// characters equal to the number of graphemes in the
/// original string.  That isn't perfect, but it should
/// be good enough to indicate that something isn't right.
/// Build the placeholder string shown when no font can shape `text`.
///
/// Returns one placeholder per grapheme, so the substitute occupies the same
/// cell count as the text it replaces. Failed text normally renders as U+FFFD,
/// but text that is *already* all U+FFFD switches to `'?'`, which keeps the
/// fallback output distinguishable from input that genuinely contained
/// replacement characters.
fn make_question_string(text: &str) -> String {
    let len = text.graphemes(true).count();
    let mut result = String::new();
    let placeholder =
        if !is_question_string(text) { std::char::REPLACEMENT_CHARACTER } else { '?' };
    for _ in 0..len {
        result.push(placeholder);
    }
    result
}

fn is_question_string(text: &str) -> bool {
    for character in text.chars() {
        if character != std::char::REPLACEMENT_CHARACTER {
            // When: `character` is not U+FFFD, so `text` carries real text rather
            // than being wholly replacement characters.
            return false;
        }
    }
    true
}

/// The parsed form of a configured feature, or `None` after naming one HarfBuzz cannot read.
fn readable_feature(feature: &str) -> Option<harfbuzz::hb_feature_t> {
    let parsed = harfbuzz::feature_from_string(feature).ok();
    if parsed.is_none() {
        crate::report_once(&format!(
            "Font feature {feature:?} is not an OpenType feature such as \"-calt\" or \"ss01\" and is \
             ignored. Check [font].features in sonicterm.toml."
        ));
    }
    parsed
}

impl HarfbuzzShaper {
    /// Build a shaper over `handles`, ordered most- to least-preferred.
    ///
    /// Faces are opened lazily: each slot starts empty and is populated on the
    /// first shaping attempt that reaches it, so a large fallback list costs
    /// nothing until it is actually consulted. Per-font HarfBuzz features come
    /// from `config` and are overridden per handle when one names its own.
    pub fn new(
        config: &ConfigHandle,
        handles: &[ParsedFont],
        configured_handle_count: usize,
    ) -> anyhow::Result<Self> {
        let lib = ftwrap::Library::new()?;
        let handles = handles.to_vec();
        let fonts = handles.iter().map(|_| RefCell::new(None)).collect();

        let lang = harfbuzz::language_from_string("en")?;

        let features: Vec<harfbuzz::hb_feature_t> = config
            .harfbuzz_features
            .iter()
            .filter_map(|feature| readable_feature(feature))
            .collect();

        Ok(Self {
            fonts,
            next_serial: Cell::new(0),
            configured_handle_count,
            handles,
            lib,
            metrics: RefCell::new(HashMap::new()),
            features,
            lang,
        })
    }

    // Lock order: font before last_size_and_dpi while shaping; release the pair before recursion and finish_shape.
    #[allow(clippy::too_many_arguments)]
    fn do_shape(
        &self,
        mut font_idx: FallbackIdx,
        text: &str,
        font_size: f64,
        dpi: u32,
        no_glyphs: &mut Vec<char>,
        presentation: Option<Presentation>,
        direction: Direction,
        range: Range<usize>,
        presentation_width: Option<&PresentationWidth>,
    ) -> anyhow::Result<Vec<GlyphInfo>> {
        let mut buf = harfbuzz::Buffer::new()?;
        // We deliberately omit setting the script and leave it to harfbuzz
        // to infer from the buffer contents so that it can correctly
        // enable appropriate preprocessing for eg: Hangul.
        buf.set_direction(match direction {
            Direction::LeftToRight => harfbuzz::hb_direction_t::HB_DIRECTION_LTR,
            Direction::RightToLeft => harfbuzz::hb_direction_t::HB_DIRECTION_RTL,
        });
        buf.set_language(self.lang);

        buf.add_str(text, range.clone());
        buf.guess_segment_properties();
        buf.set_cluster_level(
            harfbuzz::hb_buffer_cluster_level_t::HB_BUFFER_CLUSTER_LEVEL_MONOTONE_GRAPHEMES,
        );

        let unused_pair;

        // We set this to true when we've run out of fallback fonts to try.
        // In that case, we accept shaper info with codepoint==0 and
        // will use the notdef glyph from the base font.
        let mut no_more_fallbacks = false;

        loop {
            match self.load_fallback(font_idx, dpi, Some(font_size)).context("load_fallback")? {
                Some(mut pair) => {
                    // When: load_fallback produced a pair, so this font_idx has
                    // a usable face to attempt shaping with.
                    if let Some(wanted_presentation) = presentation {
                        // When: presentation names a required emoji or text
                        // form, so a mismatched face must be skipped.
                        if pair.presentation != wanted_presentation {
                            // When: pair.presentation disagrees with wanted_presentation,
                            // so this font would render the wrong form.
                            log::trace!(target: "sonicterm_font::payload",
                                "wanted presentation is {wanted_presentation:?} != font \
                                     presentation {:?} so skip \
                                     font_idx={font_idx}",
                                pair.presentation
                            );
                            font_idx += 1;
                            continue;
                        }
                    }
                    let point_size = font_size * self.handles[font_idx].scale.unwrap_or(1.);

                    // Tell harfbuzz to recompute important font metrics!
                    if *pair.last_size_and_dpi.borrow() != Some((point_size, dpi)) {
                        let selected_font_size = pair.face.set_font_size(point_size, dpi)?;

                        let pixel_size = if selected_font_size.is_scaled {
                            (point_size * dpi as f64 / 72.) as u32
                        } else {
                            // When: selected_font_size is a fixed strike rather
                            // than scalable, so its own height is the ppem.
                            selected_font_size.height as u32
                        };

                        let mut font = pair.font.borrow_mut();

                        if USE_OT_FACE {
                            font.set_ppem(pixel_size, pixel_size);
                            font.set_ptem(point_size as f32);
                            let scale = pixel_size as i32 * 64;
                            font.set_font_scale(scale, scale);
                        }

                        font.font_changed();

                        if USE_OT_FUNCS {
                            font.set_ot_funcs();
                        }
                        pair.last_size_and_dpi.borrow_mut().replace((point_size, dpi));
                    }

                    let mut font = pair.font.borrow_mut();
                    unused_pair = (!pair.shaped_any).then_some(pair.serial);
                    {
                        let _native = super::body_diagnostics::Operation::Native.start();
                        font.shape(&mut buf, pair.features.as_slice());
                    }
                    log::trace!(target: "sonicterm_font::payload",
                        "shaped font_idx={} {:?} presentation={presentation:?} as: {}",
                        font_idx,
                        &text[range.start..range.end],
                        buf.serialize(Some(&*font))
                    );
                    break;
                }
                None => {
                    // When: load_fallback returned nothing, so every configured
                    // font has been tried and these chars stay unresolved.
                    record_missing_text(no_glyphs, text);

                    if presentation.is_some() {
                        // When: presentation forced a form that no font offered,
                        // so the same fonts are retried without that constraint.
                        log::debug!(
                            "Ran out of fallback options, retry shape with no presentation"
                        );
                        // Ran out of fallbacks and we have an explicit presentation.
                        // This is a little awkward; we want to record the missing
                        // glyphs so that we can resolve them async, but we also
                        // want to try the current set of fonts without forcing
                        // the presentation match as we might find the results
                        // that way.
                        // Let's restart the shape but pretend that no specific
                        // presentation was used.
                        // We'll probably match the emoji presentation for something,
                        // but might potentially discover the text presentation for
                        // that glyph in a fallback font and swap it out a little
                        // later after a flash of showing the emoji one.
                        return self.do_shape(
                            0,
                            text,
                            font_size,
                            dpi,
                            no_glyphs,
                            None,
                            direction,
                            range,
                            presentation_width,
                        );
                    }

                    // One more go around to pick up the base font and
                    // accept using the notdef glyph from that.
                    no_more_fallbacks = true;
                    font_idx = 0;
                    continue;
                }
            }
        }

        let hb_infos = buf.glyph_infos();
        let positions = buf.glyph_positions();

        if direction == Direction::LeftToRight
            && presentation_width.is_none()
            && is_one_glyph_per_byte(hb_infos, positions, text, &range)
        {
            // When: `is_one_glyph_per_byte` holds, each glyph is one cell of its own byte, so no
            // cluster needs a map, a merge or a fallback.
            let glyphs: Vec<GlyphInfo> = hb_infos
                .iter()
                .zip(positions)
                .map(|(info, position)| {
                    let start = info.cluster as usize;
                    make_glyphinfo(&text[start..start + 1], 1, font_idx, &Info::new(info, position))
                })
                .collect();
            #[cfg(test)]
            DIRECT_SHAPES.set(DIRECT_SHAPES.get() + 1);
            if let Some(serial) = unused_pair {
                self.finish_shape(font_idx, serial, glyphs.len(), dpi);
            }
            return Ok(glyphs);
        }

        let mut cluster = Vec::with_capacity(text.len());
        let mut info_clusters: Vec<Vec<Info>> = Vec::with_capacity(text.len());

        // At this point we have a list of glyphs from the shaper.
        // Each glyph will have `info.cluster` set to the byte index
        // into `text`.  Multiple byte positions can be coalesced into
        // the same `info.cluster` value, representing text that combines
        // into a ligature.
        // It is important for the terminal to understand this relationship
        // because the cell width of that range of text depends on the unicode
        // version at the time that the text was added to the terminal.
        // To calculate the width per glyph:
        // * Make a pass over the clusters to identify the `info.cluster` starting
        //   positions of all of the glyphs
        // * Sort by info.cluster
        // * Dedup
        // * We can now get the byte length of each cluster by looking at the difference
        //   between the `info.cluster` values.
        // * `presentation_width` can be used to resolve the cell width of those
        //   byte ranges.
        // * Then distribute the glyphs across that cell width when assigning them
        //   to a GlyphInfo.
        //
        // A further complication is that the shaper may cluster in surprising ways.
        // For example, the sequence "\u{28}\u{ff9f}" is a single grapheme with
        // width of 2 cells, but harfbuzz returns that as two different clusters.
        //
        // In situations where we know better (eg: when we have presentation_width)
        // we can fixup the cluster information to be based on the cell index for
        // the harfbuzz byte start.

        let mut cluster_resolver = ClusterResolver { presentation_width, ..Default::default() };

        cluster_resolver.build(hb_infos, text, &range);
        // `trace`, not `debug`: this pretty-prints the whole resolver once per
        // shape call. No configured log level admits trace, so a user
        // following the memory-investigation procedure does not pay for it.
        log::trace!(target: "sonicterm_font::payload","cluster_resolver: {cluster_resolver:#?}");

        let info_iter = hb_infos.iter().zip(positions.iter()).peekable();
        for (info, pos) in info_iter {
            let cluster_info = match cluster_resolver.get_mut(info.cluster as usize) {
                Some(found) => found,
                None => panic!(
                    "expected cluster info.cluster {} to be in cluster_resolver",
                    info.cluster
                ),
            };
            let len = cluster_info.byte_len;

            let mut info = Info {
                // Take care to use our adjusted cluster_info.start rather
                // than the info.cluster value, otherwise the combination
                // of info.cluster + info.len will be out of bounds later
                // in this code
                cluster: cluster_info.start,
                len,
                codepoint: info.codepoint,
                x_advance: pos.x_advance,
                y_advance: pos.y_advance,
                x_offset: pos.x_offset,
                y_offset: pos.y_offset,
            };
            // `trace`, not `debug`: this fires once per shaped glyph. At debug
            // it produced 82 million lines and 2.3 GB from an idle session.
            log::trace!(target: "sonicterm_font::payload","hb info.cluster {} -> {info:?}", info.cluster);

            if info.codepoint == 0 && !no_more_fallbacks {
                cluster_info.incomplete = true;
            }

            if let Some(ref mut cluster) = info_clusters.last_mut() {
                // When: cluster is the run built so far, so this glyph may join
                // it instead of opening a new one.

                // Don't fragment runs of unresolved codepoints; they could be a sequence
                // that shapes together in a fallback font.
                if info.codepoint == 0 && !no_more_fallbacks {
                    // When: info.codepoint is notdef and fallbacks remain, so
                    // this glyph stays merged for a later font to shape.
                    let prior = cluster.last_mut().unwrap();
                    // This logic essentially merges `info` into `prior` by
                    // extending the length of prior by `info`.
                    // We can only do that if they are contiguous.
                    // Take care, as the shaper may have re-ordered things!
                    if prior.codepoint == 0 || prior.cluster == info.cluster {
                        // When: prior is itself unresolved or covers the same
                        // cluster, so the two may describe one merged run.
                        if prior.cluster + prior.len == info.cluster {
                            // When: prior ends exactly where info begins, so the
                            // two are contiguous and fold into one entry.

                            // Coalesce with prior
                            prior.len += info.len;
                            continue;
                        } else if info.cluster + info.len == prior.cluster {
                            // When: info ends where prior begins, so the shaper
                            // reordered them and they swap before merging.

                            // We actually precede prior; we must have been
                            // re-ordered by the shaper. Re-arrange and
                            // coalesce
                            std::mem::swap(&mut info, prior);
                            prior.len += info.len;
                            continue;
                        } else if info.cluster + info.len == prior.cluster + prior.len {
                            // When: info and prior end together, so info is
                            // already covered and adds nothing.

                            // Overlaps and coincide with the end of prior; this one folds away.
                            // This can happen with NFD rather than NFC text.
                            continue;
                        }
                        // log::info!("prior={:#?}, info={:#?}", prior, info);
                    }
                }

                // It is important that this bit happens after we've had the
                // opportunity to coalesce runs of unresolved codepoints,
                // otherwise we can produce incorrect shaping
                if cluster.last().unwrap().cluster == info.cluster {
                    // When: cluster's last entry names the same cluster as info,
                    // so this glyph belongs to that run rather than a new one.
                    cluster.push(info);
                    continue;
                }
            }
            info_clusters.push(vec![info]);
        }
        //  log::error!("do_shape: font_idx={} {:?} {:#?}", font_idx, &s[range.clone()], info_clusters);
        // `trace`, not `debug`: pretty-prints a `Vec<Vec<Info>>` per shape call.
        log::trace!(target: "sonicterm_font::payload","font_idx={font_idx} info_clusters: {:#?}", info_clusters);

        let mut direct_clusters = 0;

        for infos in &info_clusters {
            let cluster_info = cluster_resolver.get(infos[0].cluster).expect("assigned above");
            let sub_range = cluster_info.start..cluster_info.start + cluster_info.byte_len;
            let substr = &text[sub_range.clone()];

            if cluster_info.incomplete {
                // When: cluster_info is incomplete, so at least one glyph is
                // notdef and the next fallback font is asked to shape it.

                // One or more entries didn't have a corresponding glyph,
                // so try a fallback

                /*
                if font_idx == 0 {
                    log::error!("incomplete cluster for text={:?} {:?}", s, info_clusters);
                }
                */

                let first_info = &infos[0];

                let mut shape = match self.do_shape(
                    font_idx + 1,
                    text,
                    font_size,
                    dpi,
                    no_glyphs,
                    presentation,
                    direction,
                    // NOT! substr; this is a coalesced sequence of incomplete clusters!
                    first_info.cluster..first_info.cluster + first_info.len,
                    presentation_width,
                ) {
                    Ok(shape) => shape,
                    Err(err) => {
                        error!(
                            "font fallback shaping failed: font_idx={} bytes={} error={}",
                            font_idx + 1,
                            substr.len(),
                            crate::fallback_error_identity(&err)
                        );
                        log::trace!(target: "sonicterm_font::payload", "{err:?} for {substr:?}");
                        let replacement = make_question_string(substr);
                        let mut glyphs = self.do_shape(
                            0,
                            &replacement,
                            font_size,
                            dpi,
                            no_glyphs,
                            presentation,
                            direction,
                            0..replacement.len(),
                            None,
                        )?;
                        restore_replacement_cluster(
                            &mut glyphs,
                            cluster_info.start,
                            cluster_info.cell_width,
                        );
                        glyphs
                    }
                };

                cluster.append(&mut shape);
                continue;
            }

            let total_width: f64 = infos.iter().map(|info| info.x_advance as f64).sum();
            let mut remaining_cells = cluster_info.cell_width;

            for info in infos.iter() {
                // Proportional width based on relative pixel dimensions vs. other glyphs in
                // this same cluster
                // Note that weighted_cell_width can legitimately compute as zero here
                // for the case where a combining mark composes over another glyph
                // However, some symbol fonts have broken advance metrics and we don't
                // want those glyphs to end up with zero width, so if this run is zero
                // width then we round up to 1 cell.
                let weighted_cell_width = if total_width == 0. {
                    1
                } else {
                    // When: total_width is non-zero, so each glyph takes a share
                    // of the cluster's cells proportional to its advance.
                    (cluster_info.cell_width as f64 * info.x_advance as f64 / total_width).ceil()
                        as u8
                };
                let weighted_cell_width = weighted_cell_width.min(remaining_cells);
                remaining_cells = remaining_cells.saturating_sub(weighted_cell_width);

                let glyph = make_glyphinfo(substr, weighted_cell_width, font_idx, info);

                cluster.push(glyph);
                direct_clusters += 1;
            }
        }

        if let Some(serial) = unused_pair {
            self.finish_shape(font_idx, serial, direct_clusters, dpi);
        }

        Ok(cluster)
    }
}

impl FontShaper for HarfbuzzShaper {
    #[cfg(test)]
    fn configured_handle_count(&self) -> usize {
        self.configured_handle_count
    }

    fn shape(
        &self,
        text: &str,
        size: f64,
        dpi: u32,
        no_glyphs: &mut Vec<char>,
        presentation: Option<Presentation>,
        direction: Direction,
        range: Option<Range<usize>>,
        presentation_width: Option<&PresentationWidth>,
    ) -> anyhow::Result<Vec<GlyphInfo>> {
        let range = range.unwrap_or(0..text.len());

        log::trace!(target: "sonicterm_font::payload","shape {range:?} `{}` with presentation={presentation:?}", text.escape_debug());
        let start = std::time::Instant::now();
        let result = self.do_shape(
            0,
            text,
            size,
            dpi,
            no_glyphs,
            presentation,
            direction,
            range,
            presentation_width,
        );
        metrics::histogram!("shape.harfbuzz").record(start.elapsed());
        /*
        if let Ok(glyphs) = &result {
            for g in glyphs {
                if g.font_idx > 0 {
                    log::error!("{:#?}", result);
                    break;
                }
            }
        }
        */
        result
    }

    fn metrics_for_idx(&self, font_idx: usize, size: f64, dpi: u32) -> anyhow::Result<FontMetrics> {
        let mut pair = self
            .load_fallback(font_idx, dpi, None)?
            .ok_or_else(|| anyhow!("metrics_for_idx: there is no font with idx={font_idx}!?"))?;

        let key = MetricsKey { font_idx, size: NotNan::new(size).unwrap(), dpi };
        if let Some(metrics) = self.metrics.borrow().get(&key) {
            // When: metrics for this key were computed earlier, so the cached
            // value is reused instead of re-measuring the face.
            return Ok(*metrics);
        }

        let scale = self.handles[font_idx].scale.unwrap_or(1.);

        let selected_size = pair.face.set_font_size(size * scale, dpi)?;
        let (y_scale, raw_descender, raw_underline_thickness, raw_underline_position) = {
            // SAFETY: `pair` borrows the loaded FontPair for this whole read, so
            // its FT_Face stays alive, and set_font_size above populated the
            // size slot these metrics are read through.
            unsafe {
                let face = pair.face.face;
                (
                    (*(*face).size).metrics.y_scale.to_num::<f64>(),
                    (*(*face).size).metrics.descender.f26d6().to_num(),
                    (*face).underline_thickness as f64,
                    (*face).underline_position as f64,
                )
            }
        };
        let mut metrics = FontMetrics {
            cell_height: PixelLength::new(selected_size.height),
            cell_width: PixelLength::new(selected_size.width),
            // Note: face.face.descender is useless, we have to go through
            // face.face.size.metrics to get to the real descender!
            descender: PixelLength::new(raw_descender),
            underline_thickness: PixelLength::new(raw_underline_thickness * y_scale / 64.),
            underline_position: PixelLength::new(raw_underline_position * y_scale / 64.),
            cap_height_ratio: selected_size.cap_height_to_height_ratio,
            cap_height: selected_size.cap_height.map(PixelLength::new),
            is_scaled: selected_size.is_scaled,
            presentation: pair.presentation,
            force_y_adjust: PixelLength::new(0.),
        };

        // When the user has overridden the scale, we need to stash a y-adjustment
        // so that the glyphs are better vertically aligned
        if scale != 1.0 && metrics.is_scaled {
            let diff = metrics.descender - (metrics.descender / scale);
            metrics.force_y_adjust = diff;
        }

        self.metrics.borrow_mut().insert(key, metrics);

        log::trace!(target: "sonicterm_font::payload","metrics_for_idx={}, size={}, dpi={} -> {:?}", font_idx, size, dpi, metrics);

        Ok(metrics)
    }

    fn metrics(&self, size: f64, dpi: u32) -> anyhow::Result<FontMetrics> {
        // Returns the metrics for the selected font... but look out
        // for implausible sizes.
        // Ideally we wouldn't need this, but in the event that a user
        // has a wonky configuration we don't want to pick something
        // like a bitmap emoji font for the metrics or well end up
        // with crazy huge cells.
        // We do a sniff test based on the theoretical pixel height for
        // the supplied size+dpi.
        // If a given fallback slot deviates from the theoretical size
        // by too much we'll skip to the next slot.
        let theoretical_height = size * dpi as f64 / 72.0;
        let mut metrics_idx = 0;
        log::trace!(target: "sonicterm_font::payload",
            "compute metrics across these handles for size={}, dpi={},
             theoretical pixel height {}: {:?}",
            size,
            dpi,
            theoretical_height,
            self.handles
        );
        while let Ok(Some(mut pair)) = self.load_fallback(metrics_idx, dpi, None) {
            let selected_size = pair
                .face
                .set_font_size(size * self.handles[metrics_idx].scale.unwrap_or(1.), dpi)?;
            let diff = (theoretical_height - selected_size.height).abs();
            let factor = diff / theoretical_height;
            if factor < 2.0 {
                // When: factor is within tolerance, so this face's cell height
                // is close enough to the theoretical one to stop searching.
                log::trace!(target: "sonicterm_font::payload",
                    "idx {} cell_height is {}, which is {} away from theoretical
                     height (factor {}). Seems good enough",
                    metrics_idx,
                    selected_size.height,
                    diff,
                    factor
                );
                break;
            }
            log::trace!(target: "sonicterm_font::payload",
                "skip idx {} because diff={} factor={} theoretical_height={} cell_height={}",
                metrics_idx,
                diff,
                factor,
                theoretical_height,
                selected_size.height
            );

            if metrics_idx + 1 >= self.handles.len() {
                // When: metrics_idx names the last handle, so no better-matching
                // face remains and this one is kept despite the mismatch.
                log::warn!(
                    "metrics: I wanted to skip idx {} because diff={} factor={} \
                    theoretical_height={} cell_height={}, but there are no more \
                    fallback fonts. Metrics will likely be crazy.",
                    metrics_idx,
                    diff,
                    factor,
                    theoretical_height,
                    selected_size.height
                );
                break;
            }

            metrics_idx += 1;
        }

        self.metrics_for_idx(metrics_idx, size, dpi)
    }
}

#[derive(Debug)]
struct ClusterInfo {
    start: usize,
    byte_len: usize,
    cell_width: u8,
    incomplete: bool,
}

#[derive(Default, Debug)]
struct ClusterResolver<'a> {
    map: HashMap<usize, ClusterInfo>,
    presentation_width: Option<&'a PresentationWidth<'a>>,
    start_by_cell_idx: HashMap<usize, usize>,
}

impl<'a> ClusterResolver<'a> {
    pub fn build(
        &mut self,
        hb_infos: &[harfbuzz::hb_glyph_info_t],
        text: &str,
        range: &Range<usize>,
    ) {
        #[derive(PartialOrd, Ord, Eq, PartialEq, Copy, Clone)]
        struct Item {
            cell_idx: Option<usize>,
            start: usize,
        }

        let mut map = HashMap::new();

        for info in hb_infos.iter() {
            let start = info.cluster as usize;

            // Collect the cell index, which is the "true cluster"
            // position from our perspective: the start of the grapheme
            let cell_idx = match self.presentation_width {
                Some(presentation_width) => {
                    let cell_idx = presentation_width.byte_to_cell_idx(start);

                    let entry = self.start_by_cell_idx.entry(cell_idx).or_insert(start);
                    *entry = (*entry).min(start);

                    Some(cell_idx)
                }
                None => None,
            };

            map.entry(start).or_insert_with(|| Item { start, cell_idx });
        }

        let mut cluster_starts: Vec<Item> = map.into_values().collect();
        cluster_starts.sort();

        // If we have multiple entries with the same starting cell index,
        // remove the duplicates.  Don't do this for `None` as that will
        // falsely remove valid cluster locations in the case where
        // we have no presentation_width information.
        cluster_starts.dedup_by(|later, earlier| match (later.cell_idx, earlier.cell_idx) {
            (Some(later_cell), Some(earlier_cell)) => later_cell == earlier_cell,
            _ => false,
        });

        let mut iter = cluster_starts.iter().peekable();
        while let Some(item) = iter.next().copied() {
            let start = item.start;
            let next_start = iter.peek().map(|&&upcoming| upcoming.start).unwrap_or(range.end);
            let byte_len = next_start - start;
            let cell_width = match self.presentation_width {
                Some(presentation_width) => presentation_width.num_cells(start..next_start),
                None => UnicodeWidthStr::width(&text[start..next_start]) as u8,
            };
            self.map.entry(start).or_insert_with(|| ClusterInfo {
                start,
                byte_len,
                cell_width,
                incomplete: false,
            });
        }
    }

    pub fn get_mut(&mut self, start: usize) -> Option<&mut ClusterInfo> {
        match self.presentation_width {
            Some(presentation_width) => {
                let cell_idx = presentation_width.byte_to_cell_idx(start);
                let actual_start = self.start_by_cell_idx.get(&cell_idx)?;
                self.map.get_mut(actual_start)
            }
            None => self.map.get_mut(&start),
        }
    }

    pub fn get(&self, start: usize) -> Option<&ClusterInfo> {
        match self.presentation_width {
            Some(presentation_width) => {
                let cell_idx = presentation_width.byte_to_cell_idx(start);
                let actual_start = self.start_by_cell_idx.get(&cell_idx)?;
                self.map.get(actual_start)
            }
            None => self.map.get(&start),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Faces this thread's shapers opened, so a test can count reopenings.
    static FACES_OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Shape results converted without cluster handling.
    static DIRECT_SHAPES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Sends every result through the general cluster handling.
    static GENERAL_PATH_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
#[path = "harfbuzz_tests.rs"]
mod harfbuzz_tests;

#[cfg(test)]
#[path = "harfbuzz_direct_tests.rs"]
mod harfbuzz_direct_tests;

#[cfg(test)]
#[path = "harfbuzz_marks_tests.rs"]
mod harfbuzz_marks_tests;
