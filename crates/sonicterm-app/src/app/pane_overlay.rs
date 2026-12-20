//! One overlay cache per pane. Preparation borrows the complete grid; consumers only need its view.

use std::sync::Arc;

use arc_swap::ArcSwapOption;
use sonicterm_grid::grid::{Grid, GridView};
use sonicterm_ui::search::SearchState;
use sonicterm_ui::selection::{revalidate_selection, Selection};

use super::frame_counters::{SearchStage, VtFrameStats};
use super::pane_refresh::apply_validated_selection;
use super::search_handle::prepare_measured;
use super::status_line::SelStatus;

/// Normalized (column, absolute row) endpoints from `CopyModeState::selected_range`.
pub(super) type CopyRange = ((usize, usize), (usize, usize));

/// The field's immediate edit scan carries query, mode, case and epoch together. A clone shares
/// the compiled matcher and ranges. Navigation and the caret are never read back from this seed.
#[derive(Clone, Debug)]
pub(super) struct OverlayRequest {
    query: Option<SearchState>,
    // The visible selection segment needs an extent even when instrumentation is off.
    pub(super) counts_selection: bool,
    selection_epoch: u64,
    selection: Option<Selection>,
    copy_range: Option<CopyRange>,
}

impl OverlayRequest {
    /// Capture after input, not during drawing. The caller advances selection_epoch on selection or copy edits.
    pub(super) fn capture(
        search: Option<&SearchState>,
        selection_epoch: u64,
        selection: Option<Selection>,
        copy_range: Option<CopyRange>,
    ) -> Self {
        Self {
            query: search.cloned(),
            counts_selection: true,
            selection_epoch,
            selection,
            copy_range,
        }
    }

    fn query_epoch(&self) -> Option<u64> {
        self.query.as_ref().map(SearchState::query_epoch)
    }
}

/// Borrow the event-loop owners only while installing an accepted view. No worker owns the live field.
pub(super) struct OverlayTarget<'ui> {
    pub(super) pane_id: u64,
    pub(super) search: Option<&'ui mut SearchState>,
    pub(super) selection_epoch: u64,
    pub(super) selection: &'ui mut Option<Selection>,
    pub(super) copy_range: Option<CopyRange>,
    pub(super) anchor: &'ui mut (u64, u16),
    pub(super) status: &'ui mut SelStatus,
}

/// One producer measurement, consumed once even when a viewport-only replacement shares the scan.
#[derive(Debug)]
pub(super) struct OverlayWork {
    pub(super) search: Option<SearchStage>,
    pub(super) cells_read: Option<u64>,
}

/// Owned by active demand, not the producer's lifetime. Only the single producer updates the cache.
pub(super) struct OverlayDemand {
    pane_id: u64,
    request: OverlayRequest,
    stats: Option<Arc<VtFrameStats>>,
    // Only the UI advances this projection. The producer's cached selection can be a frame ahead.
    applied_selection: ArcSwapOption<Selection>,
    cached: ArcSwapOption<PreparedOverlay>,
}

impl OverlayDemand {
    pub(super) fn new(
        pane_id: u64,
        request: OverlayRequest,
        stats: Option<Arc<VtFrameStats>>,
    ) -> Self {
        Self {
            pane_id,
            applied_selection: ArcSwapOption::from(request.selection.map(Arc::new)),
            request,
            stats,
            cached: ArcSwapOption::empty(),
        }
    }

    /// Compare borrowed inputs before cloning the field. Navigation never supersedes a scan.
    pub(super) fn matches(
        &self,
        pane_id: u64,
        search: Option<&SearchState>,
        selection_epoch: u64,
        selection: Option<Selection>,
        copy_range: Option<CopyRange>,
        counts_selection: bool,
    ) -> bool {
        self.pane_id == pane_id
            && self.request.counts_selection == counts_selection
            && self.request.selection_epoch == selection_epoch
            && self.applied_selection.load().as_deref() == selection.as_ref()
            && self.request.copy_range == copy_range
            && same_query(self.request.query.as_ref(), search)
    }

    /// Capture only the selection and a search seed. Do not expose a mutable or incomplete
    /// immediate overlay through the shared cache until the parser has been released.
    pub(super) fn capture(&self, owner_epoch: u64, grid: &Grid) -> Option<Arc<PreparedOverlay>> {
        let mut worker = OverlayWorker { prepared: self.cached.load_full(), defer: true };
        worker.prepare(self.pane_id, owner_epoch, grid, &self.request, None)
    }

    /// Complete a bounded input off-lock. A larger document leaves its seed for the worker.
    pub(super) fn finish_capture(
        &self,
        prepared: &mut Arc<PreparedOverlay>,
        input: Option<&sonicterm_grid::grid::SmallSearch>,
        reusable: bool,
    ) {
        if self.cached.load().as_ref().is_some_and(|old| Arc::ptr_eq(old, prepared)) {
            // When: cached is the exact prepared overlay, its work has already been recorded.
            return;
        }
        let overlay = Arc::get_mut(prepared).expect("new overlay has not been published");
        let mut search =
            (self.stats.is_some() && self.request.query.is_some()).then(SearchStage::default);
        if let Some(field) = &mut overlay.matches {
            if input.is_some() || !overlay.deferred {
                let (refreshed, _) = SearchStage::measure(search.as_mut(), field, |field| {
                    if let Some(input) = input {
                        field.complete_small(input);
                    }
                    input.is_some()
                });
                if let Some(stage) = &mut search {
                    stage.refreshes = u64::from(refreshed);
                }
                overlay.deferred = false;
            }
        }
        if let Some(stats) = &self.stats {
            let work = Arc::new(OverlayWork {
                search: search.filter(|_| !overlay.deferred),
                cells_read: overlay.cells_read,
            });
            stats.note_overlay(work.search.as_ref(), work.cells_read);
            overlay.work.store(Some(work));
        }
        self.cached
            .store((reusable || prepared.has_pending_search()).then(|| Arc::clone(prepared)));
    }

    pub(super) fn scanning(&self) -> bool {
        self.cached.load().as_ref().is_some_and(|overlay| overlay.has_pending_search())
    }

    /// Measure a worker turn separately from the short guarded selection pass.
    pub(super) fn stats(&self) -> Option<&VtFrameStats> {
        self.stats.as_deref()
    }

    /// Validate the exact demand before mutating either live overlay; a stale result consumes no work.
    pub(super) fn apply(
        &self,
        owner_epoch: u64,
        grid: &GridView,
        prepared: &PreparedOverlay,
        target: OverlayTarget<'_>,
    ) -> Result<Option<Arc<OverlayWork>>, ()> {
        if !self.matches(
            target.pane_id,
            target.search.as_deref(),
            target.selection_epoch,
            *target.selection,
            target.copy_range,
            prepared.counts_selection,
        ) || !prepared.selection_follows(*target.selection)
            || !prepared.is_current(target.pane_id, owner_epoch, grid, &self.request)
        {
            // When: target or grid differs from this publication, neither part of it is safe to install.
            return Err(());
        }
        if target.search.is_some_and(|field| !prepared.apply_search(field, grid.view_top_abs())) {
            // When: a newer field binding rejects the scan, do not apply the accompanying selection either.
            return Err(());
        }
        let previous = *target.selection;
        prepared.apply_selection(target.selection, target.anchor, target.status);
        if previous != *target.selection {
            self.applied_selection.store(target.selection.map(Arc::new));
        }
        Ok(prepared.work.swap(None))
    }
}

fn same_query(left: Option<&SearchState>, right: Option<&SearchState>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.query_epoch() == right.query_epoch()
                && left.query == right.query
                && left.mode == right.mode
                && left.case_sensitive == right.case_sensitive
        }
        (None, None) => true,
        _ => false,
    }
}

/// A scan and selection projected from the exact grid incarnation and owner used to produce a view.
#[derive(Debug)]
pub(super) struct PreparedOverlay {
    pane_id: u64,
    owner_epoch: u64,
    identity: u64,
    screen: u64,
    size: u64,
    revision: u64,
    evicted: u64,
    content_seq: u64,
    query_epoch: Option<u64>,
    counts_selection: bool,
    selection_epoch: u64,
    selection: Option<Selection>,
    copy_range: Option<CopyRange>,
    matches: Option<SearchState>,
    deferred: bool,
    // An ordered, same-revision refinement never mutates the frozen viewport or its damage.
    progress: ArcSwapOption<SearchState>,
    work: ArcSwapOption<OverlayWork>,
    validated_selection: Option<Selection>,
    status: SelStatus,
    /// Charge only on a new publication, not on a repeated borrow of the same Arc.
    pub(super) cells_read: Option<u64>,
}

impl PreparedOverlay {
    /// The counted selection extent this overlay published, read through its status.
    #[cfg(test)]
    pub(super) fn extent(&self) -> Option<sonicterm_ui::selection::SelectionExtent> {
        self.status.counted_extent()
    }

    fn same_request(&self, request: &OverlayRequest) -> bool {
        self.query_epoch == request.query_epoch()
            && self.counts_selection == request.counts_selection
            && self.selection_epoch == request.selection_epoch
            && self.selection == request.selection
            && self.copy_range == request.copy_range
    }

    /// Check the current request and owner before installing either part of a publication.
    pub(super) fn is_current(
        &self,
        pane_id: u64,
        owner_epoch: u64,
        view: &GridView,
        request: &OverlayRequest,
    ) -> bool {
        self.pane_id == pane_id
            && self.owner_epoch == owner_epoch
            && self.identity != 0
            && self.identity == view.identity()
            && self.screen == view.screen_epoch()
            && self.size == view.size_generation()
            && self.revision == view.revision()
            && self.evicted == view.scrollback_evicted()
            && self.content_seq == view.content_seq()
            && self.same_request(request)
    }

    /// Install the scan only if the live search still owns this edit; the field decides focus.
    pub(super) fn apply_search(&self, search: &mut SearchState, view_top: u64) -> bool {
        let progress = self.progress.load();
        let result = if self.deferred {
            progress.as_deref()
        } else {
            // When: deferred is false, the captured field already contains the complete scan.
            self.matches.as_ref()
        };
        result.is_some_and(|scan| search.adopt_prepared(scan, view_top))
    }

    pub(super) fn search_pane(&self) -> u64 {
        self.pane_id
    }

    pub(super) fn search_seed(&self) -> Option<(u64, &SearchState)> {
        self.matches
            .as_ref()
            .filter(|_| self.deferred && self.progress.load().is_none())
            .map(|field| (self.pane_id, field))
    }

    /// A completed result can follow a viewport move; a partial result belongs to one loan only.
    fn complete(&self) -> bool {
        !self.deferred
            || self.progress.load().as_ref().is_some_and(|field| !field.history_pending())
    }

    pub(super) fn has_pending_search(&self) -> bool {
        !self.complete()
    }

    pub(super) fn publish_search(&self, result: SearchState) {
        self.progress.store(Some(Arc::new(result)));
    }

    /// Only the exact validated projection can advertise Copy. Its history prefix may lie
    /// outside the frozen viewport, and the original request can predate an eviction or repaint.
    pub(super) fn selection_available(&self, pane_id: u64, selection: Option<&Selection>) -> bool {
        self.pane_id == pane_id
            && selection.is_some_and(|range| range.pane_id == Some(pane_id) && !range.is_empty())
            && self.validated_selection.as_ref() == selection
    }

    /// Accept only the original range or its surviving projection from a prior publication of this request.
    fn selection_follows(&self, selection: Option<Selection>) -> bool {
        let (Some(mut original), Some(current)) = (self.selection, selection) else {
            // When: selection is absent, allow only a clear. Demand checks that the UI applied it.
            return selection.is_none() && self.validated_selection.is_none();
        };
        let Some(removed) = current.scrollback_evicted.checked_sub(original.scrollback_evicted)
        else {
            // When: current predates the request, its endpoints cannot derive from the original range.
            return false;
        };
        if original.start.0.min(original.end.0) < removed
            || current.content_seq < original.content_seq
            || self.validated_selection.is_some_and(|validated| {
                current.scrollback_evicted > validated.scrollback_evicted
                    || current.content_seq > validated.content_seq
            })
        {
            // When: current cannot precede the surviving range, reject it. A clear has no surviving
            // range and may come from a replacement grid whose clocks are unrelated.
            return false;
        }
        original.start.0 -= removed;
        original.end.0 -= removed;
        original.scrollback_evicted = current.scrollback_evicted;
        original.content_seq = current.content_seq;
        original == current
    }

    /// Apply a current validation, preserving the event loop's drag anchor and copy notification.
    pub(super) fn apply_selection(
        &self,
        selection: &mut Option<Selection>,
        anchor: &mut (u64, u16),
        status: &mut SelStatus,
    ) {
        if self.selection_follows(*selection) {
            apply_validated_selection(selection, anchor, self.validated_selection);
            status.adopt_count(&self.status);
        }
    }
}

/// Owned by the pane's existing VT worker. No pending list: a newer request replaces the last one.
#[derive(Default)]
pub(super) struct OverlayWorker {
    defer: bool,
    prepared: Option<Arc<PreparedOverlay>>,
}

impl OverlayWorker {
    /// Prepare under the authoritative parser guard. An inactive request releases the cached overlay.
    pub(super) fn prepare(
        &mut self,
        pane_id: u64,
        owner_epoch: u64,
        grid: &Grid,
        request: &OverlayRequest,
        stage: Option<&mut SearchStage>,
    ) -> Option<Arc<PreparedOverlay>> {
        if request.query.is_none() && request.selection.is_none() && request.copy_range.is_none() {
            // When: request is inactive, release even the last matcher and skip all grid work.
            self.prepared = None;
            return None;
        }
        // A donor history stamp can outrun this grid's clock. Publish the exact view, but never
        // reuse its scan or selection count while the selection key cannot certify the rows.
        let reusable = grid.selection_content_key().is_some();
        let identity = grid.identity();
        let content_seq = grid.content_seq();
        let screen = grid.screen_epoch();
        let size = grid.size_generation();
        let revision = grid.revision();
        let evicted = grid.scrollback_evicted();
        let previous = self.prepared.as_deref().filter(|old| {
            reusable
                && old.pane_id == pane_id
                && old.owner_epoch == owner_epoch
                && old.identity == identity
        });
        if previous.is_some_and(|old| {
            old.screen == screen
                && old.size == size
                && old.revision == revision
                && old.evicted == evicted
                && old.content_seq == content_seq
                && old.complete()
                && old.same_request(request)
        }) {
            // When: previous already represents this exact request and grid, no row or match is visited.
            return self.prepared.clone();
        }
        let query_epoch = request.query_epoch();
        let mut deferred = false;
        let matches = request.query.as_ref().map(|seed| {
            // Only a complete prior result can prove that an offscreen row is unchanged.
            let old = previous.filter(|old| old.query_epoch == query_epoch);
            let completed = old.and_then(|old| old.progress.load_full());
            let mut scan = completed
                .as_deref()
                .filter(|field| !field.history_pending())
                .or_else(|| old.and_then(|old| old.matches.as_ref()))
                .unwrap_or(seed)
                .clone();
            if self.defer {
                // When: defer reserves a producer turn, leave the prior index available off-lock.
                deferred = !scan.query.is_empty() && (!scan.current_document(grid) || !reusable);
                if scan.query.is_empty() {
                    scan.maybe_refresh_for_revision(grid);
                }
                return scan;
            }
            if !scan.scanned_grid(grid) {
                scan.invalidate_for_new_grid();
            }
            prepare_measured(&mut scan, pane_id, grid, grid.scrollback_len() as u64, stage);
            scan
        });
        let retained = previous.filter(|old| {
            old.selection_epoch == request.selection_epoch
                && old.selection == request.selection
                && old.copy_range == request.copy_range
        });
        let mut validated_selection =
            retained.map_or(request.selection, |old| old.validated_selection);
        if validated_selection
            .as_mut()
            .is_some_and(|selected| revalidate_selection(selected, pane_id, grid))
        {
            validated_selection = None;
        }
        // Validation protects the selection even when the strip is hidden. Only a visible
        // selection segment justifies walking the range for an extent, regardless of counters.
        let mut status = SelStatus::default();
        let cells_read = if request.counts_selection {
            if let Some(old) = retained {
                status.adopt_count(&old.status);
            }
            status.count_range(validated_selection.as_ref(), request.copy_range, pane_id, grid)
        } else {
            // When: `counts_selection` is off, publish no stale extent or count measurement.
            None
        };
        let prepared = Arc::new(PreparedOverlay {
            pane_id,
            owner_epoch,
            identity,
            screen,
            size,
            revision,
            evicted,
            content_seq,
            query_epoch,
            counts_selection: request.counts_selection,
            selection_epoch: request.selection_epoch,
            selection: request.selection,
            copy_range: request.copy_range,
            deferred,
            matches,
            progress: ArcSwapOption::empty(),
            work: ArcSwapOption::empty(),
            validated_selection,
            status,
            cells_read,
        });
        // A detached capture finishes under unique ownership. A standalone worker caches here.
        self.prepared = (reusable && !self.defer).then(|| Arc::clone(&prepared));
        Some(prepared)
    }
}

impl super::WindowState {
    // Match display lifecycle visibility without consulting frame pacing or recovery deadlines.
    fn overlay_tab_index(&self) -> Option<usize> {
        (!self.hidden
            && !self.redraw.native_occluded
            && !self.redraw.backend_occluded
            && self.tabs.active().is_some())
        .then(|| self.tabs.active_index())
    }

    /// Stage the active field and ranges on UI changes, not on redraw. Focus can leave a
    /// sibling visible, so withdraw its overlay without waking any hidden or idle panes.
    pub(super) fn request_active_overlay(&mut self, selection_epoch: u64, counts_selection: bool) {
        let Some(tab) = self.overlay_tab_index().and_then(|index| self.tab_states.get_mut(index))
        else {
            // When: `overlay_tab_index` has no visible owner, do not revive withdrawn demand.
            return;
        };
        let active = tab.active_pane;
        let copy_range = self.copy_mode.as_ref().and_then(|mode| mode.selected_range());
        super::frame_counters::for_each_shown_pane(&tab.tree, &mut |id| {
            let Some(pane) = self.panes.get_mut(&id) else {
                // When: a removed pane cannot receive a new request.
                return;
            };
            let key = pane.display_key();
            if id == active {
                // A detached pane has no demand, even if its tab still names it during transfer.
                if pane.publication.requested_view().is_some() {
                    pane.request_overlay_for_status(
                        key,
                        id,
                        tab.search.as_mut(),
                        selection_epoch,
                        (self.selection, copy_range),
                        counts_selection,
                    );
                }
            } else if pane.publication.overlay_for(key).is_some() {
                // When: `overlay_for` finds a sibling's former active field, release its seed.
                pane.request_overlay_view(key, id, None, selection_epoch, None, None);
            }
        });
    }

    /// Install the accepted active entry's prepared work once, without consulting live stores.
    /// Reject stale owners and inputs before changing either field or consuming measurements.
    pub(super) fn apply_active_overlay(
        &mut self,
        entry: &super::visible_frame::DisplayEntry,
        selection_epoch: u64,
        counts_selection: bool,
    ) -> Result<Option<Arc<OverlayWork>>, ()> {
        let index = self.overlay_tab_index().ok_or(())?;
        let tab = self.tab_states.get_mut(index).ok_or(())?;
        let pane = self.panes.get(&entry.id).ok_or(())?;
        let key = entry.view.key();
        if tab.active_pane != entry.id
            || tab.tree.zoomed_pane_id().is_some_and(|zoom| zoom != entry.id)
            || pane.display_key() != key
            || !pane.display_view().is_some_and(|view| Arc::ptr_eq(view, &entry.view))
            || !pane
                .publication
                .requested_view()
                .is_some_and(|request| request.as_ptr() == Arc::as_ptr(entry.view.request()))
        {
            // When: entry no longer represents the active demand, not even its absence can clear the count.
            return Err(());
        }
        let copy_range = self.copy_mode.as_ref().and_then(|mode| mode.selected_range());
        let Some(prepared) = &entry.view.payload.overlay else {
            // When: overlay is absent, only an idle field and ranges can accept a plain view.
            if entry.view.request().overlay.is_some()
                || tab.search.is_some()
                || self.selection.is_some()
                || copy_range.is_some()
            {
                // When: the view lacks proof for an active overlay, preserve the previous UI state.
                return Err(());
            }
            self.sel_status.adopt_count(&SelStatus::default());
            return Ok(None);
        };
        if prepared.counts_selection != counts_selection {
            // When: counts_selection changed during preparation, the extent belongs to a different strip policy.
            return Err(());
        }
        let work = pane.apply_view_overlay(
            key,
            &entry.view,
            OverlayTarget {
                pane_id: entry.id,
                search: tab.search.as_mut(),
                selection_epoch,
                selection: &mut self.selection,
                copy_range,
                anchor: &mut self.select_anchor,
                status: &mut self.sel_status,
            },
        )?;
        // A flush may have delivered a complete overlay without a separate search wake.
        // Consume navigation here only after all owner, selection and query checks succeed.
        if let Some((baseline, target)) = tab.search.as_mut().and_then(|field| {
            super::search_handle::replay_navigation(field, &entry.view.payload.grid)
        }) {
            let pane = self.panes.get_mut(&entry.id).expect("validated search pane");
            // Repinning invalidates this frame. The normal post-dispatch overlay pass stages
            // the replacement outside projection, including local panes with no VT producer.
            pane.viewport_anchor.set(&mut pane.viewport_top_abs, target, baseline);
            self.redraw.overlay_dirty = true;
        }
        Ok(work)
    }
}

#[cfg(test)]
#[path = "pane_overlay_tests.rs"]
mod pane_overlay_tests;

#[cfg(test)]
#[path = "pane_overlay_window_tests.rs"]
mod pane_overlay_window_tests;
