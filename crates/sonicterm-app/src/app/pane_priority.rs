//! A bounded visual edit hint, not evidence that the input caused a PTY write or reached the screen.
//! A silent write never requests a frame. Only existing dispatches check the expiry.

use std::sync::Weak;

#[cfg(test)]
use super::pane_publication::ViewKey;
use super::pane_publication::{PaneView, ViewRequest};
use super::pane_signal::InputFlush;
use super::spawn_pane::SYNC_OUTPUT_TIMEOUT;
use super::*;

/// Native priority uses installed text. Tests also model unprojected and explicit candidates.
pub(super) enum RedrawCandidate {
    #[cfg(test)]
    Guarded,
    Installed,
    #[cfg(test)]
    Explicit(u64, ViewKey),
}

impl RedrawCandidate {
    pub(super) fn check_priority(&self) -> bool {
        #[cfg(test)]
        if matches!(self, Self::Guarded) {
            // When: self matches the guarded oracle, it has no installed edit to prioritize.
            return false;
        }
        true
    }
}

/// The latest accepted input replaces its predecessor. The rate limit survives a focus change.
#[derive(Default)]
pub(super) struct PanePriority {
    pending: Option<Demand>,
    /// Cancel a pending publication hint on focus loss without keeping a moved pane alive.
    flush_source: Option<(Weak<PaneSignal>, u64)>,
    /// Only a sole, unambiguous held route may renew a press. Never retain the key itself.
    press: Option<(u64, u64, u64)>,
    last_attempt: Option<Instant>,
    /// How far an admitted early timer-paced attempt runs ahead of the streaming slot it takes.
    claimed_lead: Option<Duration>,
    /// The slot the last early timer-paced frame used up: its end plus that lead. Pacing counts from
    /// it, so the frame moves a scheduled one forward instead of adding one.
    pub(super) borrowed_slot: Option<Instant>,
}

// Diagnostics expose neither the expected edit width nor viewport coordinates.
impl std::fmt::Debug for PanePriority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("PanePriority").field("pending", &self.pending.is_some()).finish()
    }
}

/// Bound to an exact worker demand, without keeping a retired view or its rows alive.
pub(super) struct Demand {
    pane_id: u64,
    activation: u64,
    tree_revision: u64,
    request: Weak<ViewRequest>,
    accepted_at: Instant,
    pub(super) watermark: u64,
    edit: VisibleEdit,
}

impl Demand {
    /// Inspect the validated source only after higher pacing gates release the attempt.
    pub(super) fn ready(&self, pane: &PaneState, candidate: RedrawCandidate) -> bool {
        let view = match candidate {
            #[cfg(test)]
            RedrawCandidate::Guarded => {
                // When: Guarded has no display lease, a mailbox replacement is not evidence.
                None
            }
            RedrawCandidate::Installed => pane.display_view().filter(|view| {
                // A prior layout can remain drawable, and a reissued key can name a new request.
                view.key() == pane.display_key()
                    && Arc::as_ptr(view.request()) == self.request.as_ptr()
            }),
            #[cfg(test)]
            RedrawCandidate::Explicit(pane_id, key) => {
                // When: Explicit supplies a test projection, check its pane and key independently of UI installation.
                pane.committed_view(key).filter(|_| {
                    pane_id == self.pane_id
                        && self.request.upgrade().is_some_and(|request| request.key == key)
                })
            }
        };
        view.is_some_and(|view| {
            view.output_generation > self.watermark
                && !pane.inline_images.has_images()
                && self.edit.matches(&view.payload)
        })
    }
}

/// No text, digest, or retained cell. A coincident same-width edit at the same cursor is
/// indistinguishable from an echo, so this can affect pacing only, never acknowledgement.
struct VisibleEdit {
    grid_id: u64,
    screen: u64,
    size: u64,
    evicted: u64,
    top: u64,
    row: u64,
    start: u16,
    end: u16,
    expected_seq: u64,
}

impl VisibleEdit {
    /// Require an unambiguous live-tail insertion. Enter, escape protocols, wide text, wrapped
    /// edits and replacements of existing text stay on the ordinary streaming path.
    fn capture(view: &PaneView, bytes: &[u8]) -> Option<Self> {
        const MAX_CELLS: usize = 16;
        if bytes.is_empty() || bytes.len() > MAX_CELLS || !bytes.iter().all(u8::is_ascii_graphic) {
            // When: bytes do not predict a short one-cell-per-byte insertion, never guess its shape.
            return None;
        }
        let grid = &view.grid;
        let row = grid.cursor_absolute_row();
        let start = grid.cursor().col;
        let end = start.checked_add(bytes.len() as u16)?;
        let line = grid.row_at_abs(row)?;
        let expected_seq = grid.content_seq().checked_add(bytes.len() as u64)?;
        if !Self::visible(view)
            || end >= grid.cols()
            || expected_seq >= i64::MAX as u64
            || line.is_clustered()
            || !(start..end).all(|column| {
                line.get(usize::from(column))
                    .is_some_and(|cell| *cell == sonicterm_types::Cell::default())
            })
        {
            // When: line is not blank at the edit, or the stamp can saturate, changes are ambiguous.
            return None;
        }
        Some(Self {
            grid_id: grid.identity(),
            screen: grid.screen_epoch(),
            size: grid.size_generation(),
            evicted: grid.scrollback_evicted(),
            top: grid.view_top_abs(),
            row,
            start,
            end,
            expected_seq,
        })
    }

    fn visible(view: &PaneView) -> bool {
        view.grid.identity() != 0
            && !view.grid.is_alt()
            && view.viewport_top_abs.is_none()
            && view.grid.view_top_abs() == view.grid.scrollback_len() as u64
            && view.facts.cursor_visible()
    }

    /// Each plain VT write advances the content sequence once. Reject additional writes, changes
    /// outside the target, and nonprinting replies, without scanning history or the rest of the row.
    fn matches(&self, view: &PaneView) -> bool {
        use sonicterm_types::CellFlags;
        let grid = &view.grid;
        Self::visible(view)
            && grid.identity() == self.grid_id
            && grid.screen_epoch() == self.screen
            && grid.size_generation() == self.size
            && grid.scrollback_evicted() == self.evicted
            && grid.view_top_abs() == self.top
            && grid.cursor_absolute_row() == self.row
            && grid.cursor().col == self.end
            && grid.content_seq() == self.expected_seq
            && grid.row_content_seq_at_abs(self.row) == Some(self.expected_seq)
            && grid.row_at_abs(self.row).is_some_and(|line| {
                !line.is_clustered()
                    && (self.start..self.end).all(|column| {
                        line.get(usize::from(column)).is_some_and(|cell| {
                            cell.ch.is_ascii_graphic()
                                && !cell.has_fat()
                                && !cell.flags.intersects(
                                    CellFlags::HIDDEN | CellFlags::WIDE | CellFlags::WIDE_CONT,
                                )
                                && (cell.fg != cell.bg
                                    || cell.fg == sonicterm_types::Color::Default)
                        })
                    })
            })
    }
}

impl PanePriority {
    /// A repeat hold alone needs no terminal ownership check at redraw.
    pub(super) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Losing any held key ends repeat eligibility. The already accepted edit may still arrive.
    pub(super) fn release(&mut self) {
        self.press = None;
    }

    /// Revoke a different source before releasing its lease. Repeated writes to the same
    /// signal already replaced its stamp, even at the same clock instant.
    pub(super) fn replace_flush(&mut self, next: Option<(Weak<PaneSignal>, u64)>) {
        let old = self
            .flush_source
            .take()
            .filter(|(source, _)| !next.as_ref().is_some_and(|(new, _)| source.ptr_eq(new)));
        if let Some((signal, stamp)) =
            old.and_then(|(source, stamp)| source.upgrade().map(|signal| (signal, stamp)))
        {
            signal.restore_input_flush(stamp, 0);
        }
        self.flush_source = next;
    }

    /// A stale visual prediction cannot spend a frame slot but does not undo a PTY write.
    pub(super) fn invalidate_edit(&mut self) {
        self.pending = None;
        self.press = None;
    }

    /// Losing the source revokes both the visual edit and the worker's publication hint.
    pub(super) fn invalidate(&mut self) {
        self.replace_flush(None);
        self.invalidate_edit();
    }
}

impl PaneState {
    /// A local exit rewrite also advances output_generation, but only after producer handback.
    fn live_demand(&self) -> Option<Weak<ViewRequest>> {
        if !self.view_producer.is_empty() || self.exit_reported {
            // When: view_producer is available locally, no new worker publication can qualify.
            return None;
        }
        let demand = self.publication.requested_view()?;
        let request = demand.upgrade()?;
        let key = request.key;
        // Display ownership changes on detach, not on clipboard consent revocation. Require
        // current layout and style as well: a previous compatible frame cannot spend priority.
        (self.pty.is_some()
            && self.display_key() == key
            && self.read_identity.incarnation() == key.incarnation
            && key.viewport_write != u64::MAX
            && self.viewport_top_abs.is_none()
            && request.top.is_none())
        .then_some(demand)
    }
}

impl App {
    /// The strip owns keys independently of the terminal's overlay and composition routing.
    pub(super) fn priority_terminal(&self, owner: WindowId) -> bool {
        self.terminal_owns_keys(owner)
            && self.accessibility.get(&owner).is_none_or(|state| state.focus.is_none())
    }

    /// Identify the sole live source, even for IME and media edits that cannot bypass pacing. Its
    /// worker publishes the next output at once; drawing it ahead of pacing needs the verified
    /// edit [`Self::input_demand`] captures.
    pub(super) fn input_source(&self, owner: WindowId, pane_id: u64) -> Option<&PaneState> {
        if self.registry.frontmost_window != Some(owner) || !self.priority_terminal(owner) {
            // When: owner is not the foreground terminal, its output waits for quiet as usual.
            return None;
        }
        let window = self.registry.windows.get(&owner)?;
        let tab = window.tab_states.get(window.tabs.active_index())?;
        if !window.frame_deadlines_allowed() || tab.active_pane != pane_id {
            // When: pane_id is a broadcast destination, its output cannot borrow the source's priority.
            return None;
        }
        window.panes.get(&pane_id)
    }

    /// The committed generation must still match at queue submission, after motion merging.
    pub(super) fn input_demand(
        &self,
        owner: WindowId,
        pane_id: u64,
        pane: &PaneState,
        bytes: &[u8],
        accepted_at: Instant,
    ) -> Option<Demand> {
        let window = self.registry.windows.get(&owner)?;
        let tab = window.tab_states.get(window.tabs.active_index())?;
        if pane.inline_images.has_images() {
            // When: inline_images may cover the edit, leave this input on ordinary pacing.
            return None;
        }
        let request = pane.live_demand()?;
        let view = pane.committed_view(request.upgrade()?.key)?;
        Some(Demand {
            pane_id,
            activation: window.tabs.activation(),
            tree_revision: tab.tree.revision(),
            request,
            accepted_at,
            watermark: view.output_generation,
            edit: VisibleEdit::capture(&view.payload, bytes)?,
        })
    }
}

impl WindowState {
    /// Routes name recipients, not the original source. After overlapping holds no repeat can
    /// reclaim priority until another press starts from an empty set. Delivery is unaffected.
    pub(super) fn priority_key_source(
        &mut self,
        physical: PhysicalKey,
        repeat: bool,
    ) -> Option<u64> {
        let tab = self.tab_states.get(self.tabs.active_index())?;
        let pane_id = tab.active_pane;
        if !repeat {
            // When: repeat is false, only admission of this new press can authorize future repeats.
            self.redraw.priority.release();
            return Some(pane_id);
        }
        (self.redraw.priority.press == Some((pane_id, self.tabs.activation(), tab.tree.revision()))
            && self.pty_pressed_keys.len() == 1
            && self
                .pty_pressed_keys
                .get(&physical)
                .is_some_and(|routes| routes.contains_key(&pane_id)))
        .then_some(pane_id)
    }

    /// Supersede the hint even for accepted controls or stale projections, but never on refusal.
    /// `source` is the pane whose next output its worker publishes at once. Repeats of the key keep
    /// that ownership even without a verified edit.
    pub(super) fn accepted_source(
        &mut self,
        source: Option<u64>,
        demand: Option<Demand>,
        physical: Option<PhysicalKey>,
    ) {
        let state = &mut self.redraw.priority;
        let sole = self.pty_pressed_keys.is_empty()
            || physical.is_some_and(|key| {
                self.pty_pressed_keys.len() == 1 && self.pty_pressed_keys.contains_key(&key)
            });
        state.press = source.filter(|_| sole && physical.is_some()).and_then(|pane_id| {
            let tab = self.tab_states.get(self.tabs.active_index())?;
            Some((pane_id, self.tabs.activation(), tab.tree.revision()))
        });
        state.pending = demand;
    }

    /// Validate the accepted source independently of whether its edit is installed yet.
    pub(super) fn priority_source(&self, now: Instant) -> Option<(&Demand, &PaneState)> {
        self.current_source().filter(|(demand, _)| {
            now.checked_duration_since(demand.accepted_at)
                .is_some_and(|age| age < SYNC_OUTPUT_TIMEOUT)
        })
    }

    /// The pending edit while its original tab, pane and request still stand, whatever its age.
    fn current_source(&self) -> Option<(&Demand, &PaneState)> {
        let demand = self.redraw.priority.pending.as_ref()?;
        let tab = self.tab_states.get(self.tabs.active_index())?;
        if self.tabs.activation() != demand.activation
            || tab.active_pane != demand.pane_id
            || tab.tree.revision() != demand.tree_revision
        {
            // When: demand lost its original activation, returning to the pane cannot revive it.
            return None;
        }
        let pane = self.panes.get(&demand.pane_id)?;
        pane.live_demand()?.ptr_eq(&demand.request).then_some((demand, pane))
    }

    /// Leave a paced sibling its next opportunity even during sustained key repeats.
    pub(super) fn priority_available(&self, now: Instant, period: Duration) -> bool {
        self.redraw
            .priority
            .last_attempt
            .is_none_or(|last| now.saturating_duration_since(last) >= period)
    }

    /// Whether the timer paces this window's streaming: always in software, and on hardware when
    /// no display link is installed. An early echo then takes the next slot instead of adding one.
    pub(super) fn timer_paced(&self, software: bool) -> bool {
        software || self.display_link.source.is_none()
    }

    /// When an installed echo may first be admitted ahead of a timer-paced streaming slot: at once,
    /// or one period after the last early attempt. Higher gates keep their own deadlines. An
    /// expired edit still wakes once, so that admission can drop it.
    pub(super) fn early_echo_at(&self, period: Duration, software: bool) -> Option<Instant> {
        if !self.timer_paced(software)
            || self.redraw.timeout_pending
            || self.retry_not_before.is_some()
            || self.redraw.sync_hold()
        {
            // When: timer_paced is false, or timeout_pending, retry_not_before or sync_hold refuses
            // the frame, the edit has no say.
            return None;
        }
        let (demand, pane) = self.current_source()?;
        demand.ready(pane, RedrawCandidate::Installed).then(|| {
            self.redraw.priority.last_attempt.map_or(self.last_render, |last| last + period)
        })
    }

    /// Record how far the admitted attempt leads its slot at `now`, given when that slot is due;
    /// an ordinary attempt passes `None` and takes no slot.
    pub(super) fn claim_slot(&mut self, now: Instant, early_due: Option<Instant>) {
        self.redraw.priority.claimed_lead = early_due.map(|due| due.saturating_duration_since(now));
    }

    /// Charge the claimed lead once its frame reaches the screen. Any other outcome leaves pacing
    /// to the attempt clock, so a retry never waits for a slot no frame used.
    pub(super) fn settle_slot(&mut self, outcome: super::redraw::FrameSettlement, at: Instant) {
        use super::redraw::FrameSettlement;
        let shown = matches!(outcome, FrameSettlement::Presented | FrameSettlement::Cached);
        let state = &mut self.redraw.priority;
        if let Some(lead) = state.claimed_lead.take() {
            // A frame can outlast a period. Counting the next early attempt from its end keeps the
            // borrowed time below two periods.
            state.last_attempt = Some(at);
            state.borrowed_slot = shown.then(|| at + lead);
        } else if !shown && outcome != FrameSettlement::Settled {
            // When: outcome owes a retry, a slot charged earlier must not outlast the retry's own wake.
            state.borrowed_slot = None;
        }
    }

    /// An admitted candidate consumes its demand even on failure or a normally paced attempt.
    pub(super) fn spend_priority(&mut self, now: Instant, early: bool) {
        self.redraw.priority.pending = None;
        if early {
            self.redraw.priority.last_attempt = Some(now);
        }
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "pane_priority_tests.rs"]
mod pane_priority_tests;
