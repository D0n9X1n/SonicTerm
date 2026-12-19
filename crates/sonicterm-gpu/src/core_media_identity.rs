//! The frame's inline-media figures, reused while no pane's media changed: the retained byte total
//! and the identity hash. Each pane's list carries the revision its store drew at its last change,
//! so a frame whose `(pane id, revision)` list equals the previous one reuses both figures instead
//! of walking every image. Only out-of-order image ids need a set to deduplicate pixel buffers.

use sonicterm_render_model::FramePane;

/// Most panes whose revisions are kept: a frame with more recomputes its figures and keeps no
/// list, so the list never reserves more than `MEDIA_REVISIONS_CAP_BYTES`.
pub(super) const MAX_TRACKED_PANES: usize =
    super::frame_scratch::MEDIA_REVISIONS_CAP_BYTES / std::mem::size_of::<(u64, u64)>();

/// The previous frame's figures and the revisions they were computed from.
#[derive(Debug, Default)]
pub(super) struct MediaIdentityCache {
    /// Each pane's `(id, revision)` the figures below came from, in pane order.
    revisions: Vec<(u64, u64)>,
    /// The retained byte total, each shared pixel buffer counted once.
    retained_bytes: usize,
    /// The media identity hash.
    hash: u64,
    /// Whether the figures are valid for `revisions`.
    valid: bool,
}

impl MediaIdentityCache {
    /// The retained byte total and identity hash of `panes`' media. Reused when every pane's
    /// revision matches the previous frame's and none is 0 (untracked); recomputed otherwise.
    pub(super) fn figures(&mut self, panes: &[FramePane<'_>]) -> (usize, u64) {
        let unchanged = self.valid
            && self.revisions.len() == panes.len()
            && panes.iter().zip(&self.revisions).all(|(pane, (id, revision))| {
                pane.inline_media_revision != 0
                    && pane.id == *id
                    && pane.inline_media_revision == *revision
            });
        if unchanged {
            // When: unchanged, every pane holds exactly the list these figures were computed from.
            return (self.retained_bytes, self.hash);
        }
        note_recompute();
        self.retained_bytes = retained_image_bytes(panes);
        self.hash = super::kitty_placeholders::inline_media_hash(
            panes.iter().map(|pane| (pane.id, pane.inline_images.as_slice())),
        );
        if panes.len() > MAX_TRACKED_PANES {
            // When: panes.len() is over MAX_TRACKED_PANES, no list is kept, so every frame recomputes.
            self.release();
            return (self.retained_bytes, self.hash);
        }
        // The revision list is reused in place, so a changed frame allocates only when it grows,
        // and then to exactly the panes it holds: `extend` alone may double past the cap.
        self.revisions.clear();
        self.revisions.reserve_exact(panes.len());
        self.revisions.extend(panes.iter().map(|pane| (pane.id, pane.inline_media_revision)));
        self.valid = true;
        (self.retained_bytes, self.hash)
    }

    /// Bytes the revision list reserves; at most `MEDIA_REVISIONS_CAP_BYTES`, since it is only ever
    /// grown with `reserve_exact` to at most `MAX_TRACKED_PANES` pairs.
    pub(super) fn retained_bytes(&self) -> usize {
        self.revisions.capacity().saturating_mul(std::mem::size_of::<(u64, u64)>())
    }

    /// Drop the revision list, so the next frame recomputes; an occlusion trim calls it.
    pub(super) fn release(&mut self) {
        self.revisions = Vec::new();
        self.valid = false;
    }
}

/// Charge the first placement of each pixel id across all panes. In nondecreasing order,
/// duplicates are adjacent even when their placements span pane boundaries.
fn retained_image_bytes(panes: &[FramePane<'_>]) -> usize {
    let images = || panes.iter().flat_map(|pane| pane.inline_images.iter());
    let mut previous = None;
    let mut total = 0usize;
    for image in images() {
        if previous == Some(image.id) {
            // When: previous matches image.id, this placement shares the buffer already counted.
            continue;
        }
        if previous.is_some_and(|id| image.id < id) {
            // When: image.id falls below previous, a later placement may repeat any earlier id.
            // Restart from the first pane so the set also covers the ordered prefix.
            let mut seen = std::collections::HashSet::new();
            return images()
                .filter(|image| seen.insert(image.id))
                .fold(0usize, |total, image| total.saturating_add(image.bgra.len()));
        }
        total = total.saturating_add(image.bgra.len());
        previous = Some(image.id);
    }
    total
}

/// Count a recomputation, so a test can tell a reused frame from a recomputed one.
#[cfg(test)]
fn note_recompute() {
    RECOMPUTES.with(|count| count.set(count.get() + 1));
}

/// Without tests, recomputations are not counted.
#[cfg(not(test))]
fn note_recompute() {}

#[cfg(test)]
thread_local! {
    /// Recomputations on this thread, for the reuse tests.
    pub(super) static RECOMPUTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "core_media_identity_tests.rs"]
mod core_media_identity_tests;
