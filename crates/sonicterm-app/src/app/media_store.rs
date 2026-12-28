//! A pane's inline image list, shared with the frames that draw it.
//!
//! The list sits behind one `Arc`. A frame takes a snapshot by cloning that `Arc`, so collecting
//! an unchanged pane copies no image entries. A writer gets the list through `Arc::make_mut`,
//! which copies it only while a frame still holds the previous snapshot; otherwise it edits in
//! place. Pixels are already shared (`InlineImage::bgra` is an `Arc`), so even that copy moves
//! only the entries, never pixel data.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::{Mutex, MutexGuard};
use sonicterm_render_model::InlineImage;

/// One pane's inline images: written by its VT worker and the retention pass, snapshotted by frame
/// collection.
#[derive(Debug, Default)]
pub struct InlineImageStore {
    /// The current list and its revision; a frame shares this `Arc` only during assembly.
    images: Mutex<Revisioned>,
    // Priority is a scheduling hint, not permission to render from a live or stale image list.
    populated: AtomicBool,
}

/// Parser identity at the section that produced a media mutation, never a reader lease.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct MediaBatch {
    generation: u64,
    grid: u64,
    screen: u64,
    size: u64,
    sync: sonicterm_vt::vt::SyncState,
}

impl MediaBatch {
    /// Take mutation provenance before releasing the parser for decode.
    pub(in crate::app) fn capture(parser: &sonicterm_vt::vt::Parser, generation: u64) -> Self {
        let grid = parser.grid();
        Self {
            generation,
            grid: grid.identity(),
            screen: grid.screen_epoch(),
            size: grid.size_generation(),
            sync: parser.synchronized_output(),
        }
    }
}

/// The list and the revision of its last change, kept under one lock so a snapshot reads both at
/// once.
#[derive(Debug)]
struct Revisioned {
    /// The current list.
    images: Arc<Vec<InlineImage>>,
    /// Drawn from [`NEXT_REVISION`] at creation and at every write, so no two lists, in this store
    /// or any other, ever share one; 0 is never drawn.
    revision: u64,
    batch: Option<MediaBatch>,
    /// The cells of images and erases the worker has yet to bring here.
    flight: super::media_flight::FlightCells,
}

impl Default for Revisioned {
    fn default() -> Self {
        Self {
            images: Arc::default(),
            revision: next_revision(),
            batch: None,
            flight: super::media_flight::FlightCells::default(),
        }
    }
}

/// The next media revision; starts at 1, so 0 can mean "not tracked".
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

/// A revision no earlier list or change had.
// Ordering: NEXT_REVISION Relaxed; the counter only hands out distinct values and publishes nothing.
fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// A frame's view of a pane's images: the shared list and the revision it was read at. A renderer
/// that saw this revision before saw exactly this list.
#[derive(Clone, Debug, Default)]
pub struct MediaSnapshot {
    /// The list, shared with the store.
    pub images: Arc<Vec<InlineImage>>,
    /// The list's revision; 0 means untracked, which a renderer always recomputes.
    pub revision: u64,
    batch: Option<MediaBatch>,
}

impl MediaSnapshot {
    /// Check the image mutation against the already validated pane publication. An ordinary
    /// same-screen update can lead the text, but never across a Sync boundary or a resize.
    pub(in crate::app) fn compatible_with(
        &self,
        view: &crate::app::pane_publication::PublishedView<crate::app::pane_publication::PaneView>,
    ) -> bool {
        let Some(batch) = self.batch else {
            // When: no VT batch has changed the list, there is no producer boundary to cross.
            return true;
        };
        let grid = &view.payload.grid;
        if batch.grid != grid.identity() || batch.grid == 0 {
            // When: grid identity changed, generation comparisons cannot authorize a foreign store.
            return false;
        }
        // Once caught up, the grid's scroll marks handle old placements and screen transitions.
        // An older closed view must not expose an open update, even on a forced recovery draw.
        batch.generation <= view.output_generation
            || (!batch.sync.set
                && batch.sync == view.payload.facts.synchronized_output()
                && batch.screen == grid.screen_epoch()
                && batch.size == grid.size_generation())
    }
}

impl Deref for MediaSnapshot {
    type Target = Vec<InlineImage>;

    fn deref(&self) -> &Vec<InlineImage> {
        &self.images
    }
}

/// Exclusive access to a pane's images: reads see the list, and a write first makes the list this
/// store's own (copying it only if a frame still shares it) and gives it a new revision.
pub struct InlineImagesGuard<'store>(MutexGuard<'store, Revisioned>, &'store AtomicBool);

// Lifecycle: InlineImagesGuard updates populated before it releases the image lock.
impl Drop for InlineImagesGuard<'_> {
    // Ordering: Relaxed updates only the populated hint; readers never use it to access pixels.
    fn drop(&mut self) {
        let populated = self.1;
        populated.store(!self.0.images.is_empty(), Ordering::Relaxed);
    }
}

impl InlineImageStore {
    /// Reject ambiguous early echo scheduling without acquiring or retaining the image list.
    // Ordering: Relaxed reads populated only as a pacing hint; drawing always probes the store.
    pub(in crate::app) fn has_images(&self) -> bool {
        self.populated.load(Ordering::Relaxed)
    }

    /// Lock the list, waiting for the current holder.
    pub fn lock(&self) -> InlineImagesGuard<'_> {
        InlineImagesGuard(self.images.lock(), &self.populated)
    }

    /// Lock the list only if no one holds it now.
    pub fn try_lock(&self) -> Option<InlineImagesGuard<'_>> {
        self.images.try_lock().map(|guard| InlineImagesGuard(guard, &self.populated))
    }

    /// The current list and its revision for a frame, without copying the list; `None` while
    /// another thread holds the lock, so frame collection never waits on a writer. Both are read
    /// under the same lock, so the revision always names this list.
    pub fn try_snapshot(&self) -> Option<MediaSnapshot> {
        self.try_lock().map(InlineImagesGuard::snapshot)
    }
}

impl InlineImagesGuard<'_> {
    /// Stamp only actual worker edits. A refused Kitty operation leaves the previous boundary
    /// intact, and an idle trim cannot release a synchronized image by changing its revision.
    pub(in crate::app) fn record_batch(&mut self, previous: u64, batch: MediaBatch) {
        if self.0.revision != previous {
            self.0.batch = Some(batch);
        }
    }

    /// The cells in flight; neither reading nor moving them changes the list or its revision.
    pub(in crate::app) fn flight(&mut self) -> &mut super::media_flight::FlightCells {
        &mut self.0.flight
    }

    /// Identify the pre-edit list without cloning its storage or advancing its revision.
    pub(in crate::app) fn revision(&self) -> u64 {
        self.0.revision
    }

    /// Release the guard before assembly; both frame paths use the same immediate probe.
    fn snapshot(self) -> MediaSnapshot {
        MediaSnapshot {
            images: Arc::clone(&self.0.images),
            revision: self.0.revision,
            batch: self.0.batch,
        }
    }
}

impl Deref for InlineImagesGuard<'_> {
    type Target = Vec<InlineImage>;

    fn deref(&self) -> &Vec<InlineImage> {
        &self.0.images
    }
}

impl DerefMut for InlineImagesGuard<'_> {
    /// Every mutable access draws a new revision, before the list can change, so a frame never
    /// pairs a changed list with an old revision.
    fn deref_mut(&mut self) -> &mut Vec<InlineImage> {
        self.0.revision = next_revision();
        Arc::make_mut(&mut self.0.images)
    }
}

/// A pane's image list as the kitty store and the trims see it: read through `view`, and changed
/// only through `edit`, which they call only when they will change the list. On the store's guard
/// `edit` draws a new revision and may copy a list a frame still holds, so an operation that
/// changes nothing leaves both alone.
pub(in crate::app) trait ImageList {
    /// The list, read-only.
    fn view(&self) -> &[InlineImage];
    /// The list, to change it.
    fn edit(&mut self) -> &mut Vec<InlineImage>;
}

impl ImageList for Vec<InlineImage> {
    fn view(&self) -> &[InlineImage] {
        self
    }

    fn edit(&mut self) -> &mut Vec<InlineImage> {
        self
    }
}

impl ImageList for InlineImagesGuard<'_> {
    fn view(&self) -> &[InlineImage] {
        &self.0.images
    }

    fn edit(&mut self) -> &mut Vec<InlineImage> {
        self
    }
}

#[cfg(test)]
#[path = "media_store_tests.rs"]
mod media_store_tests;
