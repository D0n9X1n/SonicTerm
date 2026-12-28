//! The media half of a VT batch: decode outside every lock, store into the pane's images, and
//! produce kitty replies in stream order.

use sonicterm_vt::vt::{ImageErase, KittyAction, KittyCommand, MediaProtocol};

use super::super::media::{
    anchor_of, apply_kitty, erase_images, key_of, take_unplaced, InlineImagesGuard, KittyOp,
    MediaBatch,
};
use super::super::media_decode_stats::{DecodeOutcome, DecodeTimer};
use super::*;

/// A cursor move the host owes the parser after an image it now holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImageCursorMove {
    /// A kitty direct placement that was stored or placed.
    Kitty {
        /// Placement box width in cells (`c`), or 0.
        cols: u32,
        /// Placement box height in cells (`r`), or 0.
        rows: u32,
        /// The visible source rectangle's pixel size.
        source_px: (u32, u32),
    },
    /// A Sixel image of this decoded pixel size.
    Sixel {
        /// The decoded image's width and height in pixels.
        image_px: (u32, u32),
    },
    /// An iTerm2 image of this decoded pixel size, sent without `doNotMoveCursor=1`.
    Iterm2 {
        /// The decoded image's width and height in pixels.
        image_px: (u32, u32),
    },
}

impl ImageCursorMove {
    /// Move `parser`'s cursor past the image this move is owed for.
    pub(super) fn apply(self, parser: &mut Parser) {
        match self {
            Self::Kitty { cols, rows, source_px } => {
                parser.move_cursor_past_kitty_image(cols, rows, source_px);
            }
            Self::Sixel { image_px } => parser.move_cursor_past_sixel_image(image_px),
            Self::Iterm2 { image_px } => parser.move_cursor_past_iterm2_image(image_px),
        }
    }
}

/// Whether `event` changes the pane's images, so its place among the others matters.
pub(super) fn is_media(event: &VtEvent) -> bool {
    matches!(event, VtEvent::Media(_) | VtEvent::ImagesErased(_))
}

/// Erases of one VT batch that wait for its next image, which then replaces what they remove under
/// one lock. A program that erases and redraws its image so never shows a frame without one while
/// the new image decodes. What still waits when the batch ends is applied then.
#[derive(Default)]
pub(super) struct PendingErases {
    erases: Vec<ImageErase>,
    /// The parser's state at the last erase, for the batch's end.
    batch: Option<MediaBatch>,
    /// The image store knows of a section of this batch.
    in_flight: bool,
}

impl PendingErases {
    /// Give the image store the cells that the images of `events` name, so a resize that comes before they
    /// are stored moves them. Erases that waited through a resize are applied first, since they count the
    /// screen as it was before. The caller holds the parser, so no resize comes in between.
    pub(super) fn begin_section(&mut self, handles: &PaneVtHandles, events: &[VtEvent]) {
        let mut images = handles.inline_images.lock();
        let removed = if images.flight().moved() {
            self.settle(handles, &mut images)
        } else {
            // When: no resize `moved` anything, the erases count this section's screen and wait on.
            Vec::new()
        };
        images.flight().name(events.iter().filter_map(|event| match event {
            VtEvent::Media(media) => {
                Some((media.scroll_mark.saturating_add(u64::from(media.row)), media.col))
            }
            _ => None,
        }));
        self.in_flight = true;
        drop(images);
        drop(removed);
    }

    /// End the section in flight: apply what waits, and take the place of the images whose rows a resize
    /// cut. Until here those keep their entries, as an erase may still free their data. Returns the entries
    /// to drop after the lock.
    fn settle(
        &mut self,
        handles: &PaneVtHandles,
        images: &mut InlineImagesGuard<'_>,
    ) -> Vec<InlineImage> {
        let previous = images.revision();
        let mut removed = self.apply(images);
        if images.flight().moved() {
            removed.extend(take_unplaced(images));
        }
        if images.revision() != previous {
            removed.extend(super::super::media::trim_inline_images_charged(
                images,
                &handles.inline_media_charge,
            ));
            if let Some(batch) = self.batch {
                images.record_batch(previous, batch);
            }
        }
        removed
    }

    /// Note `erase`. Images decoded but not stored yet were drawn before it, so it applies to them now.
    fn add(
        &mut self,
        handles: &PaneVtHandles,
        staged: &mut Vec<InlineImage>,
        erase: ImageErase,
        batch: MediaBatch,
    ) {
        drop(erase_images(staged, &erase, anchor_of));
        if handles.inline_images.has_images() {
            // This worker alone stores images, so an empty store has none that the erase could cover.
            self.erases.push(erase);
            self.batch = Some(batch);
        }
    }

    /// Apply the waiting erases to `images` in order, returning the entries to drop after its lock.
    fn apply(&mut self, images: &mut InlineImagesGuard<'_>) -> Vec<InlineImage> {
        let mut removed = Vec::new();
        // Out of the store meanwhile, so its list can change.
        let flight = std::mem::take(images.flight());
        for erase in self.erases.drain(..) {
            removed.extend(erase_images(images, &erase, |image| flight.parsed_at(image)));
        }
        *images.flight() = flight;
        removed
    }

    /// Apply what waits at the end of the batch and give the freed bytes back to the pane's charge.
    pub(super) fn finish(mut self, handles: &PaneVtHandles) {
        if self.in_flight {
            // A batch without images or erases takes no lock.
            let mut images = handles.inline_images.lock();
            let removed = self.settle(handles, &mut images);
            images.flight().clear();
            drop(images);
            drop(removed);
        }
    }
}

/// Whether an iTerm2 `File=` attribute section asks the cursor to stay put (`doNotMoveCursor=1`).
fn iterm2_keeps_cursor(metadata: &str) -> bool {
    let attributes = metadata.strip_prefix("File=").unwrap_or(metadata);
    attributes.split(';').any(|attribute| attribute == "doNotMoveCursor=1")
}

/// The cursor move owed for an ordinary `media` event decoded to `image`, if any: a Sixel image,
/// or an iTerm2 image without `doNotMoveCursor=1`. An untyped kitty payload moves nothing.
fn ordinary_image_move(media: &MediaEvent, image: &InlineImage) -> Option<ImageCursorMove> {
    let image_px = (image.width, image.height);
    match media.protocol {
        MediaProtocol::Sixel => Some(ImageCursorMove::Sixel { image_px }),
        MediaProtocol::Iterm2File if !iterm2_keeps_cursor(&media.metadata) => {
            Some(ImageCursorMove::Iterm2 { image_px })
        }
        MediaProtocol::Iterm2File | MediaProtocol::Kitty => None,
    }
}

/// Decode and store one batch's media events, returning the kitty replies they owe and, in stream
/// order, the cursor moves owed for the Sixel and iTerm2 images held and for kitty direct
/// placements that were stored or placed.
///
/// Ordinary images (Sixel, iTerm2, untyped kitty) are staged and merged once, trimmed to the
/// pane's budget as they are today. A kitty command is applied in order after any staged images
/// ahead of it, so a delete or placement sees exactly the transmits before it. Decoding happens
/// before the image lock is taken, and every buffer an operation removes is dropped after the
/// lock is released. An erase takes only the images before it, whenever its turn comes in `erases`.
pub(super) fn apply_batch_media<Decode>(
    handles: &PaneVtHandles,
    media_events: Vec<VtEvent>,
    erases: &mut PendingErases,
    decode_media: &mut Decode,
    batch: MediaBatch,
) -> (Vec<u8>, Vec<ImageCursorMove>)
where
    Decode: FnMut(&MediaEvent) -> Result<InlineImage, crate::app::media::KittyError>,
{
    let stats = handles.frame_counters.as_ref().map(|counters| &counters.vt.media);
    let mut timer = DecodeTimer::new(stats, Instant::now);
    apply_batch_media_timed(handles, media_events, erases, decode_media, batch, &mut timer)
}

/// [`apply_batch_media`] with the decode timer passed in, so a test can inject its clock. Every
/// decode attempt is timed and recorded with its outcome; place and delete decode nothing.
pub(super) fn apply_batch_media_timed<Decode, Now>(
    handles: &PaneVtHandles,
    media_events: Vec<VtEvent>,
    erases: &mut PendingErases,
    decode_media: &mut Decode,
    batch: MediaBatch,
    timer: &mut DecodeTimer<'_, Now>,
) -> (Vec<u8>, Vec<ImageCursorMove>)
where
    Decode: FnMut(&MediaEvent) -> Result<InlineImage, crate::app::media::KittyError>,
    Now: FnMut() -> Instant,
{
    let mut replies = Vec::new();
    let mut moves = Vec::new();
    let mut staged = Vec::new();
    // The elapsed time of the transmit being applied, recorded once the store answers it.
    let mut transmit_elapsed = None;
    for event in media_events {
        let media = match event {
            VtEvent::Media(media) => media,
            VtEvent::ImagesErased(erase) => {
                // When: the event is an erase, it decodes nothing and waits for the next image.
                erases.add(handles, &mut staged, erase, batch);
                continue;
            }
            _ => {
                // When: is_media holds for every event passed here, no other kind arrives.
                continue;
            }
        };
        let command = (media.protocol == MediaProtocol::Kitty)
            .then(|| KittyCommand::parse(media.metadata.as_bytes()).ok())
            .flatten();
        let Some(mut command) = command else {
            // When: command is None, the event is Sixel, iTerm2 or an untyped kitty payload, drawn at its cursor.
            let (decoded, elapsed) = timer.time(|| decode_media(&media));
            // Staging keeps the newest image, so a decoded ordinary image is never refused here.
            let outcome =
                if decoded.is_ok() { DecodeOutcome::Decoded } else { DecodeOutcome::Failed };
            timer.record(elapsed, outcome);
            if let Ok(image) = decoded {
                // Staged trimming always keeps the newest image, so this one is held.
                moves.extend(ordinary_image_move(&media, &image));
                staged.push(image);
                super::super::media::trim_staged_inline_images(
                    &mut staged,
                    &handles.inline_media_charge,
                );
            }
            continue;
        };
        let mut operation = match command.action {
            KittyAction::Query => {
                // When: action is Query, the image is decoded to validate it and then dropped unstored.
                let (decoded, elapsed) = timer.time(|| decode_media(&media));
                let (message, outcome) = match decoded {
                    Ok(_) => ("OK", DecodeOutcome::Decoded),
                    Err(error) => (error.message(), DecodeOutcome::Failed),
                };
                timer.record(elapsed, outcome);
                push_reply(&mut replies, &command, message);
                continue;
            }
            KittyAction::Transmit | KittyAction::TransmitAndDisplay => {
                // When: action is Transmit or TransmitAndDisplay, the pixels are decoded here, outside every lock.
                let (decoded, elapsed) = timer.time(|| decode_media(&media));
                let image = match decoded {
                    Ok(image) => image,
                    Err(error) => {
                        // When: decoded is Err, report its format or file error without touching the store.
                        timer.record(elapsed, DecodeOutcome::Failed);
                        push_reply(&mut replies, &command, error.message());
                        continue;
                    }
                };
                // Its outcome is known once the store answers, below.
                transmit_elapsed = elapsed;
                let source_px = image.kitty.map(|tag| tag.source_px);
                KittyOp::Transmit(command.clone(), image, source_px)
            }
            KittyAction::Place => {
                KittyOp::Place(command.clone(), media.row, media.col, media.scroll_mark)
            }
            KittyAction::Delete => KittyOp::Delete(command.clone()),
        };
        merge_staged(handles, &mut staged, erases, batch);
        let transmitted = matches!(operation, KittyOp::Transmit(..));
        let (message, removed) = {
            let mut images = handles.inline_images.lock();
            // The clock is read only while the counters are on, to time the store's hold.
            let locked_at = handles.frame_counters.as_ref().map(|_| Instant::now());
            let previous = images.revision();
            let mut removed = erases.apply(&mut images);
            let named = images.flight().move_kitty(&mut operation);
            let (message, replaced) = apply_kitty(&mut images, operation);
            removed.extend(replaced);
            // Only a stored or placed image moves the cursor; a refusal leaves it where it is. The
            // held entry is the newest, read before the trim may drop it.
            // Successful numbered operations append the resolved image under this same lock.
            if message == Some("OK") && command.image_number != 0 {
                if let Some(tag) = images.last().and_then(|image| image.kitty) {
                    command.image_id = tag.image_id;
                }
            }
            // A command that draws at a cell and is not refused appends the image it drew.
            let stored = images.last().filter(|_| message == Some("OK")).map(key_of);
            if let (Some(stored), Some(named)) = (stored, named) {
                images.flight().note_stored(stored, named);
            }
            let held = message == Some("OK") && command.moves_cursor();
            if let Some(tag) = images.last().and_then(|entry| entry.kitty).filter(|_| held) {
                let [_, _, width, height] = tag.source_rect;
                if width != 0 && height != 0 {
                    moves.push(ImageCursorMove::Kitty {
                        cols: command.cols,
                        rows: command.rows,
                        source_px: (width, height),
                    });
                }
            }
            removed.extend(super::super::media::trim_inline_images_charged(
                &mut images,
                &handles.inline_media_charge,
            ));
            images.record_batch(previous, batch);
            if let (Some(counters), Some(locked_at)) = (&handles.frame_counters, locked_at) {
                // Recorded before the guard drops, so the sample is the whole critical section.
                let held_us = u64::try_from(locked_at.elapsed().as_micros()).unwrap_or(u64::MAX);
                counters.vt.kitty_store_hold.record_us(held_us);
            }
            (message, removed)
        };
        drop(removed);
        if transmitted {
            // A decoded transmit the store did not answer `OK` was refused after its decode.
            let outcome = if message == Some("OK") {
                DecodeOutcome::Decoded
            } else {
                DecodeOutcome::RefusedAfterDecode
            };
            timer.record(transmit_elapsed.take(), outcome);
        }
        if let Some(message) = message {
            push_reply(&mut replies, &command, message);
        }
    }
    merge_staged(handles, &mut staged, erases, batch);
    (replies, moves)
}

/// Merge staged ordinary images into the pane's store, unless there are none.
fn merge_staged(
    handles: &PaneVtHandles,
    staged: &mut Vec<InlineImage>,
    erases: &mut PendingErases,
    batch: MediaBatch,
) {
    if !staged.is_empty() {
        // Without staged images no lock is taken, and erases wait for the next image.
        store_staged(handles, staged, erases, batch);
    }
}

/// Apply the waiting erases and append `staged` under one lock, dropping removed buffers after it.
fn store_staged(
    handles: &PaneVtHandles,
    staged: &mut Vec<InlineImage>,
    erases: &mut PendingErases,
    batch: MediaBatch,
) {
    let removed = {
        let mut images = handles.inline_images.lock();
        let previous = images.revision();
        let mut removed = erases.apply(&mut images);
        if !staged.is_empty() {
            // Only an image to add edits the list; an erase that removed nothing keeps its revision.
            let flight = images.flight();
            staged.iter_mut().for_each(|image| flight.move_image(image));
            images.append(staged);
        }
        removed.extend(super::super::media::trim_inline_images_charged(
            &mut images,
            &handles.inline_media_charge,
        ));
        images.record_batch(previous, batch);
        removed
    };
    drop(removed);
}

/// Append `command`'s reply for `message`, unless its quiet mode or missing id suppresses it.
fn push_reply(replies: &mut Vec<u8>, command: &KittyCommand, message: &str) {
    if let Some(reply) = command.reply(message) {
        replies.extend_from_slice(&reply);
    }
}

#[cfg(test)]
#[path = "spawn_pane_media_decode_tests.rs"]
mod spawn_pane_media_decode_tests;

#[cfg(test)]
#[path = "spawn_pane_media_tests.rs"]
mod spawn_pane_media_tests;

#[cfg(test)]
#[path = "spawn_pane_media_file_tests.rs"]
mod spawn_pane_media_file_tests;

#[cfg(test)]
#[path = "spawn_pane_media_inflate_tests.rs"]
mod spawn_pane_media_inflate_tests;

#[cfg(test)]
#[path = "spawn_pane_media_erase_tests.rs"]
mod spawn_pane_media_erase_tests;

#[cfg(test)]
#[path = "spawn_pane_media_resize_tests.rs"]
mod spawn_pane_media_resize_tests;
