//! Scrollback viewport anchoring across history eviction.
//!
//! A scrolled-back pane names its top row by absolute scrollback index. Once
//! history is full, every new output line evicts the oldest row, so the same
//! index names the next row and a reader's view would creep forward one line
//! per output line. [`ViewportAnchor`] records the eviction count each pinned
//! row was measured against and subtracts later evictions, so the same text
//! stays at the top of the view while a command keeps printing.
//!
//! `PaneState::viewport_top_abs` stays the public compatibility projection.
//! Frames, hit-testing, scrollbar navigation, copy mode, and search resolve
//! through the anchor; an external assignment that differs from the last
//! projection is adopted as a new pin when the anchor next resolves it, at the
//! eviction baseline seen then.

#[cfg(test)]
use std::collections::HashMap;
use std::time::Duration;

use sonicterm_gpu::core::GpuRenderer;
use sonicterm_grid::grid::Grid;
#[cfg(test)]
use sonicterm_vt::vt::Parser;

use super::PaneState;

/// Which screen a viewport row was measured on, and that screen's incarnation.
///
/// `epoch` is the grid's screen epoch, which advances on every primary and
/// alternate transition. Primary history survives an alternate round trip, so
/// only the alternate flag and a backwards counter change row identity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ScreenIdentity {
    /// Whether the alternate screen was active.
    is_alt: bool,
    /// The grid's screen epoch at measurement.
    epoch: u64,
}

/// History identity captured under one parser lock.
///
/// A writer that computes a new viewport from a grid snapshot passes the
/// baseline taken from that same snapshot, so rows the VT thread evicts after
/// the lock is released are subtracted on the next reconciliation instead of
/// being folded into the new pin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ViewportBaseline {
    /// Screen the snapshot was taken on.
    screen: ScreenIdentity,
    /// Rows dropped from scrollback over the grid's lifetime.
    evicted: u64,
    /// Scrollback rows retained, which is also the live tail's absolute top.
    live_top: u64,
}

impl ViewportBaseline {
    /// A deferred search navigates against its displayed eviction baseline, not a newer parser.
    pub(super) fn from_search(view: &sonicterm_grid::grid::GridView) -> Self {
        Self {
            screen: ScreenIdentity { is_alt: view.is_alt(), epoch: view.screen_epoch() },
            evicted: view.scrollback_evicted(),
            live_top: view.scrollback_len() as u64,
        }
    }

    /// Capture `grid`'s screen and eviction identity.
    pub(crate) fn of(grid: &Grid) -> Self {
        Self {
            screen: ScreenIdentity { is_alt: grid.is_alt(), epoch: grid.screen_epoch() },
            evicted: grid.scrollback_evicted(),
            live_top: grid.scrollback_len() as u64,
        }
    }
}

/// A pinned absolute row and the eviction count it is valid against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pin {
    /// Absolute scrollback row shown at the top of the viewport.
    row: u64,
    /// `Grid::scrollback_evicted` when `row` was last resolved.
    evicted: u64,
    /// The row was the live top when a busy parser was scrolled up, so nobody knows yet whether
    /// history grew below it. The next measurement keeps the pin, or follows the tail if it did not.
    at_known_top: bool,
}

/// How a pane's viewport chooses its top row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum AnchorMode {
    /// Show the live screen and keep following new output.
    #[default]
    FollowTail,
    /// Keep one history row at the top of the view.
    Pinned(Pin),
    /// Only on a private display request: its top is not a pin until the producer sees the grid.
    Thumb(ThumbGrid),
}

impl AnchorMode {
    /// Pin `top` against `evicted`, or follow the tail when `top` is `None`.
    fn at(top: Option<u64>, evicted: u64) -> Self {
        top.map_or(Self::FollowTail, |row| Self::Pinned(Pin { row, evicted, at_known_top: false }))
    }

    /// The pinned row, if any.
    fn pin(self) -> Option<Pin> {
        match self {
            Self::FollowTail | Self::Thumb(_) => None,
            Self::Pinned(pin) => Some(pin),
        }
    }

    /// The compatibility projection written to `viewport_top_abs`.
    fn projection(self) -> Option<u64> {
        self.pin().map(|pin| pin.row)
    }
}

/// The press names a grid, not the history depth at which motion will be delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ThumbGrid {
    identity: u64,
    screen: u64,
    size: u64,
}

impl ThumbGrid {
    pub(super) fn capture(grid: &Grid) -> Option<Self> {
        Some(Self {
            identity: grid.selection_content_key()?.0,
            screen: grid.screen_epoch(),
            size: grid.size_generation(),
        })
    }

    pub(super) fn matches_view(self, view: &sonicterm_grid::grid::GridView) -> bool {
        self.identity == view.identity()
            && self.screen == view.screen_epoch()
            && self.size == view.size_generation()
    }
}

/// Private pane-local viewport anchor behind `PaneState::viewport_top_abs`.
///
/// Holds the active screen's mode, the screen it was last resolved on, a
/// primary-screen pin suspended while the alternate screen is active, and the
/// last projection written to the public field so an external assignment can
/// be told apart from the anchor's own rebase.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ViewportAnchor {
    /// Deliberate viewport writes supersede missed thumb motions; a history rebase does not.
    writes: u64,
    /// The active screen's viewport policy.
    mode: AnchorMode,
    /// Screen `mode` was last resolved against; `None` before first use.
    screen: Option<ScreenIdentity>,
    /// Primary-screen pin saved while the alternate screen is active.
    suspended_primary: Option<Pin>,
    /// The value this anchor last wrote to `viewport_top_abs`.
    projection: Option<u64>,
    /// The history this anchor was last measured against.
    measured: Option<ViewportBaseline>,
}

impl ViewportAnchor {
    /// Stage a gesture on a copy; the UI anchor remains drawable until acceptance.
    pub(super) fn for_thumb(mut self, grid: ThumbGrid) -> Self {
        self.mode = AnchorMode::Thumb(grid);
        self
    }

    pub(super) fn thumb(&self) -> Option<ThumbGrid> {
        match self.mode {
            AnchorMode::Thumb(grid) => Some(grid),
            _ => None,
        }
    }

    /// Resolve once against the producer's eviction baseline. Later batches continue the
    /// resolved anchor, including follow-tail, rather than replaying the absolute motion.
    pub(super) fn set_thumb(&mut self, field: &mut Option<u64>, target: u64, grid: &Grid) {
        let baseline = ViewportBaseline::of(grid);
        self.set(field, (target < baseline.live_top).then_some(target), baseline);
    }

    /// The newer of `displayed` and the history last measured. An older one would read as a replaced
    /// grid and drop the pin.
    fn newest_known(&self, displayed: Option<ViewportBaseline>) -> Option<ViewportBaseline> {
        [self.measured, displayed]
            .into_iter()
            .flatten()
            .max_by_key(|known| (known.screen.epoch, known.evicted, known.live_top))
    }

    pub(in crate::app) fn write_generation(&self) -> u64 {
        self.writes
    }

    /// Distinguish an unresolved compatibility assignment from a projected history rebase.
    pub(in crate::app) fn has_assignment(&self, field: Option<u64>) -> bool {
        field != self.projection
    }

    /// The write identity reconciliation will publish, including an unresolved field assignment.
    pub(in crate::app) fn resolved_write_generation(&self, field: Option<u64>) -> u64 {
        self.writes.saturating_add(u64::from(self.has_assignment(field)))
    }

    /// Rebase against `now`, write the projection into `field`, and return it.
    ///
    /// A `field` value that differs from the last projection was written by
    /// legacy code: it is adopted against `now` before any rebase, `None` as
    /// follow-the-tail and `Some(row)` as a pin at the current eviction count.
    /// Reconciling twice against the same baseline changes nothing.
    pub(crate) fn reconcile(
        &mut self,
        field: &mut Option<u64>,
        now: ViewportBaseline,
    ) -> Option<u64> {
        self.follow_screen(now);
        if self.has_assignment(*field) {
            // An external writer assigned `field`; pin that request at the current eviction
            // count instead of rebasing it.
            self.writes = self.resolved_write_generation(*field);
            self.mode = AnchorMode::at(*field, now.evicted);
        }
        self.rebase(now);
        self.projection = self.mode.projection();
        *field = self.projection;
        self.projection
    }

    /// What [`Self::reconcile`] would return, without committing it.
    pub(crate) fn resolve(&self, mut field: Option<u64>, now: ViewportBaseline) -> Option<u64> {
        let mut preview = *self;
        preview.reconcile(&mut field, now)
    }

    /// Repin to `top`, or follow the tail for `None`, measured against `at`.
    ///
    /// Always repins, even when `top` equals the current projection, which a
    /// plain field assignment cannot express. A pin on the primary screen
    /// replaces any suspended primary pin; one on the alternate screen leaves
    /// the suspended pin for the return to primary.
    pub(crate) fn set(&mut self, field: &mut Option<u64>, top: Option<u64>, at: ViewportBaseline) {
        self.writes = self.writes.saturating_add(1);
        self.follow_screen(at);
        self.mode = AnchorMode::at(top, at.evicted);
        if !at.screen.is_alt {
            self.suspended_primary = None;
        }
        self.projection = self.mode.projection();
        *field = self.projection;
    }

    /// Hold the current live top, `at.live_top`, until a measurement shows whether history grew.
    fn hold_known_top(&mut self, field: &mut Option<u64>, at: ViewportBaseline) {
        self.set(field, Some(at.live_top), at);
        let pin = Pin { row: at.live_top, evicted: at.evicted, at_known_top: true };
        self.mode = AnchorMode::Pinned(pin);
    }

    /// Whether every screen already follows the live tail, with no assignment left to adopt.
    fn follows_tail(&self, field: Option<u64>) -> bool {
        self.mode == AnchorMode::FollowTail
            && self.suspended_primary.is_none()
            && field.is_none()
            && !self.has_assignment(field)
    }

    /// The primary-screen row this anchor keeps on top, also while the alternate screen hides it, for a
    /// resize to move. `evicted` is the grid's eviction count. `None` while no such row is held.
    pub(super) fn primary_row(&self, evicted: u64) -> Option<u64> {
        let hidden = self.screen.is_some_and(|screen| screen.is_alt);
        let shown = self.mode.pin().filter(|_| !hidden);
        let pin = self.suspended_primary.filter(|_| hidden).or(shown)?;
        pin.row.checked_sub(evicted.checked_sub(pin.evicted)?)
    }

    /// Keep `row` of the resized `grid` on top instead of [`Self::primary_row`]. A row that is on the
    /// screen now leaves nothing to scroll back to, so the view follows the output again.
    pub(super) fn move_primary_row(&mut self, field: &mut Option<u64>, row: u64, grid: &Grid) {
        let at = ViewportBaseline::of(grid);
        let top = (row < grid.primary_screen().scrollback_len() as u64).then_some(row);
        if at.screen.is_alt {
            self.suspended_primary = AnchorMode::at(top, at.evicted).pin();
        } else {
            // When: the primary screen is shown, the view moves with the row at once.
            self.set(field, top, at);
        }
    }

    /// Follow the live tail on every screen; report whether the view moved.
    ///
    /// Submitting input returns the whole pane to its live output, so a
    /// primary pin suspended behind the alternate screen is dropped as well.
    pub(crate) fn release(&mut self, field: &mut Option<u64>) -> bool {
        self.writes = self.writes.saturating_add(1);
        let moved = field.is_some();
        self.mode = AnchorMode::FollowTail;
        self.suspended_primary = None;
        self.projection = None;
        *field = None;
        moved
    }

    /// Carry the anchor across any screen change since it was last resolved.
    fn follow_screen(&mut self, now: ViewportBaseline) {
        self.measured = Some(now);
        let Some(previous) = self.screen.replace(now.screen) else {
            // When: `previous` is absent, the anchor was never resolved and belongs to `now`.
            return;
        };
        if self.identity_regressed(previous, now) {
            // When: `identity_regressed` finds a counter moved backwards, the grid was
            // replaced and no recorded row can be rebased onto it.
            self.mode = AnchorMode::FollowTail;
            self.suspended_primary = None;
            return;
        }
        let (was_alt, is_alt) = (previous.is_alt, now.screen.is_alt);
        if !was_alt && is_alt {
            // The alternate screen opened: save the primary pin, and follow the alternate
            // screen's own tail, since it keeps no history.
            self.suspended_primary = self.mode.pin();
            self.mode = AnchorMode::FollowTail;
        } else if was_alt && !is_alt {
            // When: `was_alt` ended on the primary screen, resume the suspended pin, which
            // `rebase` then shifts by the rows evicted meanwhile.
            let resumed = self.suspended_primary.take();
            self.mode = resumed.map_or(AnchorMode::FollowTail, AnchorMode::Pinned);
        } else if is_alt && previous.epoch != now.screen.epoch {
            // When: `is_alt` holds across a changed `epoch`, a different alternate screen
            // replaced the one this pin was measured on.
            self.mode = AnchorMode::FollowTail;
        }
    }

    /// Whether a counter moved backwards, which a continuous grid never does.
    fn identity_regressed(&self, previous: ScreenIdentity, now: ViewportBaseline) -> bool {
        now.screen.epoch < previous.epoch
            || [self.mode.pin(), self.suspended_primary]
                .into_iter()
                .flatten()
                .any(|pin| pin.evicted > now.evicted)
    }

    /// Shift a primary pin by the rows evicted since it was last resolved.
    ///
    /// A surviving row keeps its text; an evicted one clamps to the oldest
    /// retained row, or follows the tail when no history remains.
    fn rebase(&mut self, now: ViewportBaseline) {
        let AnchorMode::Pinned(pin) = self.mode else {
            // When: `mode` follows the tail, there is no pinned row to rebase.
            return;
        };
        if now.screen.is_alt {
            // When: `is_alt`, the eviction count only tracks primary history, so an alternate
            // screen pin keeps its row and readers clamp it to the live screen.
            return;
        }
        // `follow_screen` resets a pin whose count exceeds `now`, so this never saturates.
        let delta = now.evicted.saturating_sub(pin.evicted);
        if pin.at_known_top && now.evicted == pin.evicted && pin.row >= now.live_top {
            // When: `at_known_top` and no history grew, the row is the live tail itself.
            self.mode = AnchorMode::FollowTail;
            return;
        }
        let pinned = |row| Pin { row, evicted: now.evicted, at_known_top: false };
        self.mode = if pin.row >= delta {
            AnchorMode::Pinned(pinned(pin.row - delta))
        } else if now.live_top > 0 {
            // When: the pinned row was evicted but `live_top` shows history remains, clamp to
            // the oldest retained row.
            AnchorMode::Pinned(pinned(0))
        } else {
            // When: the pinned row was evicted and no history remains, the view follows the
            // live tail again.
            AnchorMode::FollowTail
        };
    }
}

impl PaneState {
    /// Repin this pane's viewport so absolute history row `top` is at its top.
    ///
    /// `None` follows the live tail. Unlike assigning `viewport_top_abs`, this
    /// repins even when `top` equals the current value, measuring the row
    /// against the grid's current eviction count. Takes the parser lock, so a
    /// caller that already holds it must not call this.
    pub fn pin_viewport_top(&mut self, top: Option<u64>) {
        let at = ViewportBaseline::of(crate::app::frame_counters::lock_parser(&self.parser).grid());
        self.set_viewport_top_at(at, top);
    }

    /// Repin to `top` against a baseline captured under the lock that chose it.
    pub(crate) fn set_viewport_top_at(&mut self, at: ViewportBaseline, top: Option<u64>) {
        self.viewport_anchor.set(&mut self.viewport_top_abs, top, at);
        self.adopt_display_view();
    }

    /// Rebase the anchor against `grid` and commit the projection.
    pub(crate) fn reconcile_viewport(&mut self, grid: &Grid) -> Option<u64> {
        self.viewport_anchor.reconcile(&mut self.viewport_top_abs, ViewportBaseline::of(grid))
    }

    /// The anchored viewport top against `grid`, without committing it.
    pub(crate) fn resolved_viewport(&self, grid: &Grid) -> Option<u64> {
        self.viewport_anchor.resolve(self.viewport_top_abs, ViewportBaseline::of(grid))
    }

    /// The absolute row at the top of the view, clamped to the live screen.
    pub(crate) fn resolved_view_top(&self, grid: &Grid) -> u64 {
        GpuRenderer::resolved_view_top_abs_legacy(grid, self.resolved_viewport(grid))
    }

    /// Move the view by `delta_lines`, clamped to the retained history; negative goes back into it.
    /// Reaching the live bottom follows new output again. Returns `false`, moving nothing, on the
    /// alternate screen, which keeps no history, and for a pane no view was ever shown of.
    ///
    /// A parser busy with output is not waited for, because every window shares the event loop: the
    /// move then starts from what the pane last showed, and the anchor moves the row as later
    /// evictions are seen. With no older row known, a move back stops following the tail, so the
    /// rows on screen stay there if the output pushes them into history.
    pub(crate) fn scroll_view_by(&mut self, delta_lines: i32) -> bool {
        let free = crate::app::frame_counters::try_lock_parser_for(&self.parser, Duration::ZERO)
            .map(|parser| ViewportBaseline::of(parser.grid()));
        let displayed =
            || self.display_view().map(|view| ViewportBaseline::from_search(&view.payload.grid));
        let Some(now) = free.or_else(|| self.viewport_anchor.newest_known(displayed())) else {
            // When: neither the parser nor `newest_known` answers, no rows were shown to move from.
            return false;
        };
        if now.screen.is_alt {
            // When: `is_alt`, the program owns scrolling. A later busy parser is answered from here.
            self.viewport_anchor.measured = Some(now);
            return false;
        }
        let top = self
            .viewport_anchor
            .resolve(self.viewport_top_abs, now)
            .map_or(now.live_top, |row| row.min(now.live_top));
        let distance = u64::from(delta_lines.unsigned_abs());
        let moved = if delta_lines < 0 {
            top.saturating_sub(distance)
        } else {
            // When: `delta_lines` is positive the view moves toward the live bottom.
            top.saturating_add(distance)
        };
        if free.is_none() && delta_lines < 0 && moved >= now.live_top {
            // The known history is empty, but the busy parser may be adding rows to it.
            self.viewport_anchor.hold_known_top(&mut self.viewport_top_abs, now);
            self.adopt_display_view();
        } else {
            // When: `moved` lies inside the known history, or the move is down, it can be placed now.
            self.set_viewport_top_at(now, (moved < now.live_top).then_some(moved));
        }
        true
    }

    /// Whether every screen of this pane already follows the live tail.
    pub(super) fn follows_tail(&self) -> bool {
        self.viewport_anchor.follows_tail(self.viewport_top_abs)
    }

    /// Follow the live tail on every screen; report whether the view moved.
    pub(crate) fn release_viewport(&mut self) -> bool {
        let moved = self.viewport_anchor.release(&mut self.viewport_top_abs);
        self.adopt_display_view();
        moved
    }
}

/// Viewport projections one frame presents, from a single reconcile pass.
///
/// Both render collectors read every pane's `PaneRender` viewport and the
/// active window's frame viewport from this value, so the two cannot diverge.
#[cfg(test)]
#[derive(Debug, Clone, Default)]
pub(crate) struct FrameViewports {
    /// Missing entries follow the live tail. A delayed thumb can overwrite a pin with `None`.
    pub(crate) per_pane: HashMap<u64, Option<u64>>,
    /// Rebased `viewport_top_abs` of the active pane, for the window's frame facts.
    pub(crate) active: Option<u64>,
}

#[cfg(test)]
impl FrameViewports {
    /// The projection for `pane_id`; a pane the frame did not hold follows the tail.
    pub(crate) fn of(&self, pane_id: u64) -> Option<u64> {
        self.per_pane.get(&pane_id).copied().flatten()
    }
}

/// Rebase every held pane's viewport against the parser snapshot a frame
/// presents, and return the projections that frame reads.
///
/// Both render collectors consume the returned value, so each pane's
/// `PaneRender` viewport and the active window's frame viewport come from one
/// reconcile pass.
#[cfg(test)]
pub(crate) fn reconcile_held_viewports<'a>(
    panes: &mut crate::app::PaneMap,
    held: impl IntoIterator<Item = (u64, &'a Parser)>,
    active_pane: u64,
) -> FrameViewports {
    let mut frame = FrameViewports::default();
    for (pane_id, parser) in held {
        if let Some(pane) = panes.get_mut(&pane_id) {
            // Reconcile even a tail follower: leaving the alternate screen can restore a pin.
            // Held IDs are unique, so a tail needs no entry in this fresh frame.
            let top = pane.reconcile_viewport(parser.grid());
            if top.is_some() {
                frame.per_pane.insert(pane_id, top);
            }
        }
    }
    frame.active = frame.of(active_pane);
    frame
}

#[cfg(test)]
#[path = "viewport_anchor_tests.rs"]
mod viewport_anchor_tests;
