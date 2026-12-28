//! Kitty graphics on the host side: pixel decoding for `f=24/32/100`, and the store operations
//! that tag, place and delete kitty images inside a pane's inline-image vector.
//!
//! Kitty images live in the same per-pane vector, behind the same lock and charge, as every other
//! inline image, so the process ceiling, the idle trim and the memory report cover them without
//! a second store. An entry's [`KittyTag`] says how it is shown; several entries share one pixel
//! buffer and `id` when an image has several placements, and retention counts that buffer once.

use sonicterm_render_model::{InlineImage, KittyShow, KittyTag};
use sonicterm_vt::vt::{
    EraseScope, ImageErase, KittyAction, KittyCommand, KittyDelete, MediaEvent,
};

use super::{
    decode_encoded_image, inline_image_decode_dimensions_allowed, rgba_to_retained_bgra,
    ImageAnchor, ImageList, NOWHERE,
};

/// Wire errors contain fixed text only. Never include an OS error or the transmitted path.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) enum KittyError {
    Invalid,
    BadPng,
    #[cfg(unix)]
    BadFile,
    Unsupported,
}

impl KittyError {
    pub(in crate::app) fn message(self) -> &'static str {
        match self {
            Self::Invalid => "EINVAL:invalid image data",
            Self::BadPng => "EBADPNG:cannot decode",
            #[cfg(unix)]
            Self::BadFile => {
                // When: Unix file media return BadFile, do not disclose the pathname or failure reason.
                "EBADF:Failed to read image file"
            }
            Self::Unsupported => "ENOTSUPPORTED:unsupported transmission medium",
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(in crate::app) static INFLATE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

type DecodedPixels = (u32, u32, Vec<u8>);

/// Decode one complete wire payload in the worker. Both file reads and inflation precede storage.
pub(super) fn decode_kitty_pixels(
    event: &MediaEvent,
) -> Result<(DecodedPixels, (u32, u32)), KittyError> {
    use base64::Engine;
    use sonicterm_vt::vt::{KittyMedium, MAX_MEDIA_PAYLOAD_BYTES};
    let command =
        KittyCommand::parse(event.metadata.as_bytes()).map_err(|_| KittyError::Invalid)?;
    let png = command.format == 100;
    let error = if png { KittyError::BadPng } else { KittyError::Invalid };
    let mut bytes = match command.medium {
        KittyMedium::Direct => {
            base64::engine::general_purpose::STANDARD.decode(&event.data).map_err(|_| error)?
        }
        #[cfg(unix)]
        KittyMedium::File | KittyMedium::TempFile => {
            // When: Unix supplies a File or TempFile, resolve it only here in the unlocked decode step.

            super::media_kitty_file::read_image(&event.data, &command)
                .map_err(|_| KittyError::BadFile)?
        }
        #[cfg(not(unix))]
        KittyMedium::File | KittyMedium::TempFile => {
            // When: a non-Unix worker receives a File or TempFile, refuse without touching the filesystem.
            return Err(KittyError::Unsupported);
        }
        KittyMedium::Refused => {
            // When: the medium is Refused, never treat an object name as direct pixel data.
            return Err(KittyError::Unsupported);
        }
    };
    let (width, height) = (command.width_px, command.height_px);
    let channels = if command.format == 24 { 3 } else { 4 };
    let limit = if png {
        command.size as usize
    } else {
        // When: png is false, reject invalid dimensions before multiplying or starting the inflater.
        if !inline_image_decode_dimensions_allowed(width, height) {
            // When: width or height exceeds a decode limit, allocation is not permitted.
            return Err(KittyError::Invalid);
        }
        width as usize * height as usize * channels
    };
    if command.compressed {
        // When: compressed is set, only the bounded output may reach the pixel decoder.
        if limit == 0 || limit > MAX_MEDIA_PAYLOAD_BYTES {
            // When: limit cannot bound the output within the per-image budget, refuse before inflation.
            return Err(error);
        }
        #[cfg(test)]
        INFLATE_CALLS.set(INFLATE_CALLS.get() + 1);
        bytes = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&bytes, limit)
            .map_err(|_| error)?;
    }
    if png {
        // When: png is set, the materialized IHDR supplies the dimensions before retention resizes it.
        let source_px = kitty_source_size(&bytes).ok_or(error)?;
        let pixels = decode_encoded_image(&bytes, Some(image::ImageFormat::Png)).ok_or(error)?;
        return Ok((pixels, source_px));
    }
    if bytes.len() != limit {
        // When: bytes do not exactly fill the declared raw image, partial pixels are not drawable.
        return Err(error);
    }
    let image = if channels == 3 {
        image::DynamicImage::ImageRgb8(
            image::RgbImage::from_raw(width, height, bytes).ok_or(error)?,
        )
    } else {
        // When: channels is four, the materialized pixels carry straight alpha.
        image::DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(width, height, bytes).ok_or(error)?,
        )
    };
    Ok((rgba_to_retained_bgra(image).ok_or(error)?, (width, height)))
}

/// The PNG decoder validates the materialized header and enforces the dimension limits.
fn kitty_source_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

/// Most kitty placements one pane may hold. Each is a cheap entry sharing its image's buffer, but
/// a client repeating `a=p` must not grow the store without bound.
pub(in crate::app) const MAX_KITTY_PLACEMENTS: usize = 1024;

/// What the worker does with one kitty event once its pixels, if any, are decoded.
// Clone only in tests: the differential test applies one operation to two stores.
#[cfg_attr(test, derive(Clone))]
pub(in crate::app) enum KittyOp {
    /// Store `image` under the command's id and show it as the command asks; the size is the
    /// transmitted one, or `None` to use the decoded size.
    Transmit(KittyCommand, InlineImage, Option<(u32, u32)>),
    /// Add a placement of an existing image at the event's cursor: its row, column and scroll mark.
    Place(KittyCommand, u16, u16, u64),
    /// Remove placements and possibly data.
    Delete(KittyCommand),
}

/// How a transmit or place command shows its image.
fn show_for(command: &KittyCommand) -> KittyShow {
    // a=t stores the image without showing it, even with U=1.
    if command.action == KittyAction::Transmit {
        KittyShow::Upload
    } else if command.virtual_placement {
        // When: virtual_placement is set on a=T or a=p, the image draws only through placeholder cells.
        KittyShow::Virtual { cols: command.cols, rows: command.rows }
    } else {
        // When: neither a Transmit action nor virtual_placement applies, a=T draws at the capture cursor.
        KittyShow::Anchored { cols: command.cols, rows: command.rows }
    }
}

impl KittyOp {
    /// The cell this draws its image at: the row, the column and the scroll count. `None` if it only stores
    /// or deletes one, or shows it through placeholder cells, which have places of their own.
    pub(in crate::app) fn drawn_at(&mut self) -> Option<(&mut u16, &mut u16, &mut u64)> {
        let (command, cell) = match self {
            KittyOp::Transmit(command, image, _) => {
                (command, (&mut image.row, &mut image.col, &mut image.scroll_mark))
            }
            KittyOp::Place(command, row, col, mark) => (command, (row, col, mark)),
            KittyOp::Delete(_) => {
                // When: the operation is a Delete, it names an image and no cell.
                return None;
            }
        };
        matches!(show_for(command), KittyShow::Anchored { .. }).then_some(cell)
    }
}

/// Whether `entry` is a kitty placement: a tagged entry that is not a plain upload.
fn is_placement(entry: &InlineImage) -> bool {
    matches!(entry.kitty, Some(tag) if tag.show != KittyShow::Upload)
}

/// Count `images` visited by one scan, so a test can pin how many entries an operation reads.
#[cfg(test)]
fn note_visits(visited: usize) {
    SCAN_VISITS.with(|visits| visits.set(visits.get() + visited));
}

/// Without tests, scans are not counted.
#[cfg(not(test))]
fn note_visits(_visited: usize) {}

#[cfg(test)]
thread_local! {
    /// Store entries the operations on this thread have read, for the scan-count tests.
    pub(super) static SCAN_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The pane lock covers both choosing this unused id and installing the numbered image.
fn fresh_id(images: &[InlineImage]) -> u32 {
    let used: std::collections::HashSet<_> =
        images.iter().filter_map(|entry| entry.kitty.map(|tag| tag.image_id)).collect();
    // The bounded pane store cannot exhaust the nonzero client ids.
    (1..=u32::MAX).find(|id| !used.contains(id)).expect("bounded image store")
}

/// Pixel ids increase at decode. Repositioning a placement changes list order, not pixel age.
fn newest_id(images: &[InlineImage], number: u32) -> u32 {
    images
        .iter()
        .filter(|image| number != 0 && tag_of(image).image_number == number)
        .max_by_key(|image| image.id)
        .map_or(0, |image| tag_of(image).image_id)
}

/// Apply one kitty operation to a pane's images, returning the reply message and the entries
/// removed, which the caller drops after releasing the image lock. The list is edited only when
/// the operation changes it: a refusal or a command that matches nothing only reads it.
pub(in crate::app) fn apply_kitty(
    images: &mut impl ImageList,
    operation: KittyOp,
) -> (Option<&'static str>, Vec<InlineImage>) {
    match operation {
        KittyOp::Transmit(mut command, mut image, source_px) => {
            // When: operation is Transmit, the image replaces every entry of its id before it is tagged and stored.
            if command.image_number != 0 {
                command.image_id = fresh_id(images.view());
            }
            let show = show_for(&command);
            // A displayed transmit adds a placement; at the cap it is refused unless it replaces one of its own.
            // One pass counts every placement and the ones this transmit replaces, and finds the
            // first entry it replaces, where the removal starts.
            note_visits(images.view().len());
            let mut placements = 0usize;
            let mut replaced_placements = 0usize;
            let mut first_own = None;
            for (index, entry) in images.view().iter().enumerate() {
                let own = command.image_id != 0 && tag_of(entry).image_id == command.image_id;
                if own && first_own.is_none() {
                    first_own = Some(index);
                }
                if is_placement(entry) {
                    placements += 1;
                    replaced_placements += usize::from(own);
                }
            }
            if show != KittyShow::Upload && placements - replaced_placements >= MAX_KITTY_PLACEMENTS
            {
                // When: show adds a placement and placement_count minus replaced_placements is at the cap, it is refused.
                return (Some("ENOSPC:too many placements"), vec![image]);
            }
            let removed = if command.image_id == 0 {
                // When: image_id is 0 the image is anonymous: nothing to replace, and an unshown upload is unreachable.
                if show == KittyShow::Upload {
                    // When: show is Upload for an anonymous image, nothing could ever place it, so it is dropped.
                    return (Some("OK"), vec![image]);
                }
                Vec::new()
            } else {
                // When: image_id is nonzero, every earlier entry under it is replaced.
                take_from(images, first_own, |entry| tag_of(entry).image_id == command.image_id)
            };
            image.kitty = Some(
                KittyTag {
                    image_id: command.image_id,
                    image_number: command.image_number,
                    placement_id: command.placement_id,
                    show,
                    source_px: source_px.unwrap_or((image.width, image.height)),
                    source_rect: [0; 4],
                }
                .with_source_rect(command.source_rect),
            );
            images.edit().push(image);
            (Some("OK"), removed)
        }
        KittyOp::Place(mut command, row, col, scroll_mark) => {
            // When: operation is Place, a stored entry of the id is cloned into a new placement.
            if command.image_number != 0 {
                command.image_id = newest_id(images.view(), command.image_number);
            }
            let replaces = |entry: &InlineImage| {
                let tag = tag_of(entry);
                tag.image_id == command.image_id
                    && (tag.show == KittyShow::Upload
                        || (command.placement_id != 0 && tag.placement_id == command.placement_id))
            };
            // One pass finds the first stored entry of the id, counts placements, notes whether
            // this placement replaces one (which keeps the count) rather than adding one, and
            // finds the first entry it replaces, where the removal starts.
            note_visits(images.view().len());
            let mut source = None;
            let mut placements = 0usize;
            let mut replaces_placement = false;
            let mut first_replaced = None;
            for (index, entry) in images.view().iter().enumerate() {
                if source.is_none()
                    && command.image_id != 0
                    && tag_of(entry).image_id == command.image_id
                {
                    source = Some(entry);
                }
                if first_replaced.is_none() && replaces(entry) {
                    first_replaced = Some(index);
                }
                if is_placement(entry) {
                    placements += 1;
                    replaces_placement |= replaces(entry);
                }
            }
            let Some(source) = source else {
                // When: source is None, no stored entry has image_id: kitty answers ENOENT and places nothing.
                return (Some("ENOENT:no such image"), Vec::new());
            };
            // Only replacing an existing placement keeps the count; placing an upload adds one.
            if !replaces_placement && placements >= MAX_KITTY_PLACEMENTS {
                // When: replaces_placement is false and placement_count is at the cap, the new placement is refused.
                return (Some("ENOSPC:too many placements"), Vec::new());
            }
            let source_px = tag_of(source).source_px;
            let mut placed = source.clone();
            placed.row = row;
            placed.col = col;
            placed.scroll_mark = scroll_mark;
            placed.kitty = Some(
                KittyTag {
                    image_id: command.image_id,
                    image_number: tag_of(&placed).image_number,
                    placement_id: command.placement_id,
                    source_px,
                    source_rect: [0; 4],
                    show: if command.virtual_placement {
                        KittyShow::Virtual { cols: command.cols, rows: command.rows }
                    } else {
                        // When: virtual_placement is clear, a=p draws at the cursor like a=T.
                        KittyShow::Anchored { cols: command.cols, rows: command.rows }
                    },
                }
                .with_source_rect(command.source_rect),
            );
            let placed_buffer = std::sync::Arc::clone(&placed.bgra);
            let mut removed = take_from(images, first_replaced, replaces);
            images.edit().push(placed);
            // An upload or a replaced placement shares the placed entry's buffer; dropping it frees nothing.
            removed.retain(|entry| !std::sync::Arc::ptr_eq(&entry.bgra, &placed_buffer));
            (Some("OK"), removed)
        }
        KittyOp::Delete(command) => (None, delete(images, &command)),
    }
}

/// Remove placements selected by id or number, keeping or freeing the data.
fn delete(images: &mut impl ImageList, command: &KittyCommand) -> Vec<InlineImage> {
    let (id, free) = match command.delete {
        Some(KittyDelete::ById) => (command.image_id, false),
        Some(KittyDelete::ByIdFree) => (command.image_id, true),
        Some(KittyDelete::ByNumber | KittyDelete::ByNumberFree) => (
            newest_id(images.view(), command.image_number),
            command.delete == Some(KittyDelete::ByNumberFree),
        ),
        Some(KittyDelete::Visible | KittyDelete::VisibleFree | KittyDelete::Unsupported) | None => {
            // When: delete names the visible placements, the parser raised it as an erase; others are ignored.
            return Vec::new();
        }
    };
    if id == 0 {
        // When: id is 0, the command names no image, so nothing matches.
        return Vec::new();
    }
    let mut removed = take_where(images, |entry| {
        let tag = tag_of(entry);
        tag.image_id == id
            && tag.show != KittyShow::Upload
            && (command.placement_id == 0 || tag.placement_id == command.placement_id)
    });
    // One pass over what remains answers both questions: is any placement of id left, and is any
    // entry of id left at all. `has_upload` is read only when no placement is left, so then every
    // entry it saw is an upload.
    note_visits(images.view().len());
    let (still_placed, has_upload) = images
        .view()
        .iter()
        .filter(|entry| tag_of(entry).image_id == id)
        .fold((false, false), |(placed, _), entry| (placed || is_placement(entry), true));
    // With free set and no placement of id left, the stored upload is freed too; without free, it is kept.
    if free && !still_placed {
        removed.extend(take_where(images, |entry| tag_of(entry).image_id == id));
    } else if !still_placed {
        // When: still_placed is false without free, the data stays as an unshown upload.
        if let (false, Some(kept)) = (has_upload, removed.pop()) {
            images.edit().push(into_upload(kept));
        }
    }
    removed
}

/// A deleted placement's entry as the unshown upload that keeps its image's data.
fn into_upload(mut entry: InlineImage) -> InlineImage {
    let tag = tag_of(&entry);
    entry.kitty = Some(KittyTag {
        placement_id: 0,
        show: KittyShow::Upload,
        source_rect: [0, 0, tag.source_px.0, tag.source_px.1],
        ..tag
    });
    entry
}

/// Remove the images `erase` covers, returning the entries for the caller to drop after it releases
/// the image lock. Uploads are not on the screen, and a virtual placement draws only through the
/// placeholder cells, which the erase already cleared, so both stay. A list with no covered image is
/// only read. `anchor` tells where an image is, counted as the erase counts.
pub(in crate::app) fn erase_images(
    images: &mut impl ImageList,
    erase: &ImageErase,
    anchor: impl Fn(&InlineImage) -> ImageAnchor,
) -> Vec<InlineImage> {
    let text = erase.scope() == EraseScope::Text;
    let keeps_data = erase.scope() == EraseScope::KittyPlacements;
    take_placements(images, keeps_data, |entry| {
        let (boxed, source_px) = match entry.kitty {
            Some(KittyTag { show: KittyShow::Anchored { cols, rows }, source_rect, .. }) => {
                ((cols, rows), (source_rect[2], source_rect[3]))
            }
            None if text => ((0, 0), (entry.width, entry.height)),
            _ => {
                // When: the entry is not drawn at its anchor, or is no kitty image a kitty delete names.
                return false;
            }
        };
        erase.covers(anchor(entry), boxed, source_px)
    })
}

/// Remove the images whose cell a resize cut, which it moved to [`NOWHERE`]. A kitty image keeps its data,
/// since its program was told that the terminal has it. One without a cell of its own has none to lose.
pub(in crate::app) fn take_unplaced(images: &mut impl ImageList) -> Vec<InlineImage> {
    take_placements(images, true, |entry| entry.draws_at_anchor() && entry.scroll_mark == NOWHERE)
}

/// Move the entries matching `gone` out of `images`. With `keeps_data`, an image that a kitty command can
/// still name stays as an upload once no placement of it is left.
fn take_placements(
    images: &mut impl ImageList,
    keeps_data: bool,
    gone: impl FnMut(&InlineImage) -> bool,
) -> Vec<InlineImage> {
    let mut removed = take_where(images, gone);
    if keeps_data && !removed.is_empty() {
        // One entry of each addressable image left unplaced stays as an upload.
        let mut held: std::collections::HashSet<u32> =
            images.view().iter().map(|entry| tag_of(entry).image_id).collect();
        held.insert(0);
        let kept = removed.extract_if(.., |entry| held.insert(tag_of(entry).image_id));
        images.edit().extend(kept.map(into_upload));
    }
    removed
}

/// The kitty tag of `entry`, or an id-0 tag for untagged images, which no kitty command names.
fn tag_of(entry: &InlineImage) -> KittyTag {
    entry.kitty.unwrap_or(KittyTag {
        image_id: 0,
        image_number: 0,
        placement_id: 0,
        show: KittyShow::Anchored { cols: 0, rows: 0 },
        source_px: (entry.width, entry.height),
        source_rect: [0, 0, entry.width, entry.height],
    })
}

/// Move every entry matching `predicate` out of `images`, preserving the order of both the taken
/// and the kept entries. A list with no match is only read.
fn take_where(
    images: &mut impl ImageList,
    mut predicate: impl FnMut(&InlineImage) -> bool,
) -> Vec<InlineImage> {
    let first = images.view().iter().position(&mut predicate);
    note_visits(first.map_or(images.view().len(), |index| index + 1));
    take_from(images, first, predicate)
}

/// Move every entry matching `predicate` out of `images`, given `first`, the index of the first
/// match (`None` when nothing matches, which leaves the list unedited). Entries before `first` are
/// not read again.
fn take_from(
    images: &mut impl ImageList,
    first: Option<usize>,
    mut predicate: impl FnMut(&InlineImage) -> bool,
) -> Vec<InlineImage> {
    let Some(first) = first else {
        // When: first is None, no entry matches, so the list is neither edited nor copied.
        return Vec::new();
    };
    let list = images.edit();
    note_visits(list.len() - first);
    list.extract_if(first.., |entry| predicate(entry)).collect()
}

#[cfg(test)]
#[path = "media_kitty_tests.rs"]
mod media_kitty_tests;

#[cfg(test)]
#[path = "media_kitty_reference.rs"]
mod media_kitty_reference;

#[cfg(test)]
#[path = "media_kitty_fold_tests.rs"]
mod media_kitty_fold_tests;
