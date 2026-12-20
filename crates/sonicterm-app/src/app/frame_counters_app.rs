//! App-owned counter admission, window dispatch and gated wake accounting.

use sonicterm_ui::search::SearchState;

use super::*;
use crate::app::TabState;

impl super::super::App {
    /// Enable frame totals and raw guard recording regardless of the log filter. Only an App that has
    /// created no window, pane or renderer accepts it, so no reader ever sees the gate change.
    ///
    /// # Errors
    ///
    /// Returns [`FrameCountersTooLate`] once the App has created a window or a pane.
    #[doc(hidden)]
    pub fn force_frame_counters_on(&mut self) -> Result<(), FrameCountersTooLate> {
        if self.diagnostics.frame_counters_sealed.get() {
            // When: `frame_counters_sealed` is set, a window or pane exists and may have read the gate.
            return Err(FrameCountersTooLate);
        }
        // An explicit consumer also needs raw records when desktop tracing already enabled totals.
        let counters = self.frame_counters.get_or_insert_with(AppFrameCounters::new);
        counters
            .correlation
            .get_or_insert_with(crate::app::guard_correlation::GuardCorrelation::new);
        Ok(())
    }

    /// The start of a timed dispatch; `None`, with no clock read, when the gate is off.
    pub(in crate::app) fn frame_clock_start(&self) -> Option<Instant> {
        self.frame_counters.as_ref().map(|_| Instant::now())
    }

    /// Count a `new_events` wake by its cause.
    pub(in crate::app) fn note_frame_wake(&mut self, cause: &winit::event::StartCause) {
        if let Some(counters) = self.frame_counters.as_mut() {
            // The gate is on, so every wake counts; none authorizes a line by itself.
            counters.note_wake(cause);
        }
    }

    /// Count a `user_event` wake.
    pub(in crate::app) fn note_frame_user_wake(&mut self) {
        if let Some(counters) = self.frame_counters.as_mut() {
            // The gate is on, so every user event counts.
            counters.wake_user += 1;
        }
    }

    /// Count status line work with `update`, when the gate is on.
    pub(in crate::app) fn note_status_line(
        &mut self,
        update: impl FnOnce(&mut StatusLineCounters),
    ) {
        if let Some(counters) = self.frame_counters.as_mut() {
            // The gate is on, so the status line work is counted.
            update(&mut counters.status_line);
        }
    }

    /// Add the time since `started` to the startup step `step` picks, when the gate is on.
    pub(in crate::app) fn note_startup(
        &mut self,
        started: Instant,
        step: impl FnOnce(&mut StartupSpans) -> &mut u64,
    ) {
        if let Some(counters) = self.frame_counters.as_mut() {
            // The gate is on, so the step's time is recorded.
            let elapsed_ns = Instant::now().saturating_duration_since(started).as_nanos();
            *step(&mut counters.startup) += u64::try_from(elapsed_ns).unwrap_or(u64::MAX);
        }
    }

    /// Record a pane creation that started at `started`, when the gate is on.
    pub(in crate::app) fn note_pane_create(&mut self, started: Instant) {
        if let Some(counters) = self.frame_counters.as_mut() {
            // The gate is on, so the creation's time is recorded.
            let elapsed_us = Instant::now().saturating_duration_since(started).as_micros();
            counters.pane_create.record_us(u64::try_from(elapsed_us).unwrap_or(u64::MAX));
        }
    }

    /// Apply `update` to the hover counters, when the gate is on; nothing runs when it is off.
    pub(in crate::app) fn note_hover(&mut self, update: impl FnOnce(&mut HoverCounters)) {
        if let Some(counters) = self.frame_counters.as_mut() {
            // The gate is on, so the hover work is counted.
            update(&mut counters.hover);
        }
    }

    /// Record a dispatch started at `started`, when the gate is on.
    pub(in crate::app) fn note_frame_dispatch(
        &mut self,
        kind: DispatchKind,
        started: Option<Instant>,
    ) {
        if let (Some(started), Some(counters)) = (started, self.frame_counters.as_mut()) {
            // the gate is on, the dispatch's duration is recorded.
            counters.record_dispatch(kind, micros_between(started, Instant::now()));
        }
    }

    /// A `RedrawRequested` for window `id`: count it and take the pending flush of each pane it
    /// draws, the active tab's leaves or only its zoomed pane. A hidden pane's flush stays
    /// pending until a redraw shows it. The tree is walked in place, allocating nothing.
    pub(in crate::app) fn note_redraw_requested(&mut self, id: winit::window::WindowId) {
        let Some(window) = self.registry.windows.get_mut(&id) else {
            // When: the window is gone, there is nothing to count.
            return;
        };
        let Some(counters) = window.redraw.frame_counters.as_deref_mut() else {
            // When: the window's `frame_counters` is None, the gate is off; no flush atomic is touched.
            return;
        };
        counters.redraw_requested += 1;
        let Some(tab) = window.tab_states.get(window.tabs.active_index()) else {
            // When: no tab state matches `active_index`, the window draws no pane and takes no flush.
            return;
        };
        let (panes, now_ns) = (&window.panes, flush_clock_ns());
        for_each_shown_pane(&tab.tree, &mut |pane_id| {
            if let Some(pane) = panes.get(&pane_id).and_then(|pane| pane.frame_counters.as_ref()) {
                // the shown pane counts, its pending flush is taken.
                counters.take_flush(&pane.pending_flush, now_ns);
            }
        });
    }

    /// Record a `window_event` dispatch for window `id` started at `started`. `counted` says
    /// whether the window counted when the dispatch began. A window the dispatch closed gets
    /// this time before its `final=1` line prints and its totals move to `closed_windows`.
    pub(in crate::app) fn note_window_handler(
        &mut self,
        id: winit::window::WindowId,
        started: Instant,
        counted: bool,
    ) {
        let Some(app) = self.frame_counters.as_mut() else {
            // When: `frame_counters` is None, the gate is off and no clock is read.
            return;
        };
        let elapsed_us = micros_between(started, Instant::now());
        let live = self
            .registry
            .windows
            .get_mut(&id)
            .and_then(|window| window.redraw.frame_counters.as_deref_mut());
        let closing = app.closing.as_mut().filter(|closing| counted && closing.id == id);
        if let Some(counters) = live {
            // the window still exists and counts, its handler time is recorded.
            counters.note_handler(elapsed_us);
        } else if let Some(closing) = closing {
            // When: `closing` holds this window, its own dispatch closed it; the time joins it first.
            closing.counters.note_handler(elapsed_us);
        } else if counted {
            // When: the window `counted` but already retired, the time joins closed_windows.
            app.closed_windows.record_histogram_us("handler", HistogramUnit::Millis, elapsed_us);
        }
        app.dispatching = None;
        app.finish_closing();
    }

    /// Start window `id`'s `window_event` dispatch, returning whether the window counts. If
    /// the dispatch closes it, its `final=1` line waits until its handler time is recorded.
    pub(in crate::app) fn begin_window_handler(&mut self, id: winit::window::WindowId) -> bool {
        let Some(app) = self.frame_counters.as_mut() else {
            // When: `frame_counters` is None, the gate is off and nothing is written.
            return false;
        };
        // A window an earlier dispatch closed without recording its time is finalized now.
        app.finish_closing();
        app.dispatching = Some(id);
        self.registry.windows.get(&id).is_some_and(|window| window.redraw.frame_counters.is_some())
    }

    /// Count one serviced output event (`PaneOutput` or `RequestRedraw`) for window `id`.
    pub(in crate::app) fn note_user_request_redraw(&mut self, id: winit::window::WindowId) {
        let window = self.registry.windows.get_mut(&id);
        if let Some(counters) =
            window.and_then(|window| window.redraw.frame_counters.as_deref_mut())
        {
            // the window counts, the output's redraw request is recorded.
            counters.note_user_request();
        }
    }

    /// Open one dispatch on the event-loop thread for this App.
    pub(in crate::app) fn frame_dispatch_scope(&self) -> DispatchScope {
        // Each dispatch starts a fresh once-per-window redraw record.
        self.dispatch_redraws.begin();
        DispatchScope::enter(
            self.frame_counters.as_ref().map(|counters| Arc::clone(&counters.dispatch)),
        )
    }

    /// The counter handles for a pane being created; `None` when the gate is off. The first
    /// pane seals the gate with a plain write to event-loop-owned state.
    pub(in crate::app) fn pane_frame_counters(&self) -> Option<PaneFrameCounters> {
        self.diagnostics.frame_counters_sealed.set(true);
        // The gate is now fixed, so the foreground worker's statistics are too.
        self.services.fg_probes.seal_stats(
            self.frame_counters.as_ref().map(|counters| Arc::clone(&counters.fg_worker)),
        );
        self.frame_counters
            .as_ref()
            .map(|counters| PaneFrameCounters::new(Arc::clone(&counters.vt)))
    }
}

/// Visit each pane a tab with `tree` draws: only the zoomed pane while one is zoomed, otherwise
/// every leaf in order. It recurses in place, so a redraw allocates nothing to find its panes.
pub(crate) fn for_each_shown_pane(
    tree: &sonicterm_ui::pane::PaneTree,
    visit: &mut impl FnMut(u64),
) {
    if let Some(zoomed) = tree.zoomed_pane_id() {
        visit(zoomed);
    } else {
        // When: `zoomed_pane_id` is None, every leaf of the tab is drawn.
        for_each_leaf(tree, visit);
    }
}

/// Visit every leaf of `tree`, first subtree first.
pub(super) fn for_each_leaf(tree: &sonicterm_ui::pane::PaneTree, visit: &mut impl FnMut(u64)) {
    match tree {
        sonicterm_ui::pane::PaneTree::Leaf { id, .. } => visit(*id),
        sonicterm_ui::pane::PaneTree::Split { first, second, .. } => {
            for_each_leaf(first, visit);
            for_each_leaf(second, visit);
        }
    }
}

/// One preparation or apply site. A revision can refresh without visiting any rows.
#[derive(Debug)]
pub(in crate::app) struct SearchStage {
    duration: Histogram,
    full_scans: u64,
    rows_scanned: u64,
    stamp_checks: u64,
    rebased_matches: u64,
    /// Preparation calls that refreshed the grid identity or revision, even if they visited no rows.
    pub(in crate::app) refreshes: u64,
}

impl Default for SearchStage {
    fn default() -> Self {
        Self {
            duration: Histogram::new(HistogramUnit::Micros),
            full_scans: 0,
            rows_scanned: 0,
            stamp_checks: 0,
            rebased_matches: 0,
            refreshes: 0,
        }
    }
}

impl SearchStage {
    /// Measure only `operation`, returning whether its matcher changed (including to an empty/invalid one).
    pub(in crate::app) fn measure<Result>(
        stage: Option<&mut Self>,
        search: &mut SearchState,
        operation: impl FnOnce(&mut SearchState) -> Result,
    ) -> (Result, bool) {
        Self::measure_edit(stage, std::time::Duration::ZERO, search, operation)
    }

    /// Include editor time even when the immutable input is captured between editing and matching.
    pub(in crate::app) fn measure_edit<Result>(
        stage: Option<&mut Self>,
        editor: std::time::Duration,
        search: &mut SearchState,
        operation: impl FnOnce(&mut SearchState) -> Result,
    ) -> (Result, bool) {
        let Some(stage) = stage else {
            // When: stage is absent, skip both clock reads and the work snapshots.
            return (operation(search), false);
        };
        let before = search.work();
        let checks_before = search.stamp_checks();
        let started = Instant::now();
        let result = operation(search);
        let ended = Instant::now();
        let after = search.work();
        stage.duration.record_us(micros_between(started, ended + editor));
        stage.full_scans += after.full_scans.wrapping_sub(before.full_scans);
        stage.rows_scanned += after.rows_scanned.wrapping_sub(before.rows_scanned);
        stage.stamp_checks += search.stamp_checks().wrapping_sub(checks_before);
        stage.rebased_matches += after.rebased_matches.wrapping_sub(before.rebased_matches);
        (result, before.matcher_builds != after.matcher_builds)
    }
}

impl VtFrameStats {
    /// Record one matcher turn. Deltas retain work from cancelled scans without charging adoption.
    pub(in crate::app) fn note_history_turn(
        &self,
        before: sonicterm_ui::search::SearchWork,
        checks: u64,
        started: Instant,
        search: &SearchState,
        first: bool,
    ) {
        let after = search.work();
        let mut stage = SearchStage {
            full_scans: after.full_scans.wrapping_sub(before.full_scans),
            rows_scanned: after.rows_scanned.wrapping_sub(before.rows_scanned),
            stamp_checks: search.stamp_checks().wrapping_sub(checks),
            rebased_matches: after.rebased_matches.wrapping_sub(before.rebased_matches),
            refreshes: u64::from(first),
            ..Default::default()
        };
        stage.duration.record_us(micros_between(started, Instant::now()));
        self.note_overlay(Some(&stage), None);
    }

    /// Count completed preparation on the producing thread, independently of UI adoption.
    // Ordering: counter, overlay_sel_counts and overlay_sel_cells use Relaxed for totals, not view publication.
    pub(in crate::app) fn note_overlay(
        &self,
        search: Option<&SearchStage>,
        cells_read: Option<u64>,
    ) {
        if let Some(stage) = search {
            self.overlay_search.add(&stage.duration);
            for (counter, amount) in [
                (&self.overlay_refreshes, stage.refreshes),
                (&self.overlay_full_scans, stage.full_scans),
                (&self.overlay_stamp_checks, stage.stamp_checks),
                (&self.overlay_rebased_matches, stage.rebased_matches),
                (&self.overlay_rows_scanned, stage.rows_scanned),
            ] {
                if amount != 0 {
                    counter.fetch_add(amount, Ordering::Relaxed);
                }
            }
        }
        if let Some(cells) = cells_read {
            // A capped extent can cost zero cells. Only None means no count was performed.
            self.overlay_sel_counts.fetch_add(1, Ordering::Relaxed);
            self.overlay_sel_cells.fetch_add(cells, Ordering::Relaxed);
        }
    }
}

/// Cumulative measurements shared by key/IME edits and both redraw roles.
#[derive(Debug)]
pub(in crate::app) struct SearchCounters {
    parser_wait: Histogram,
    parser_hold: Histogram,
    dispatch: Histogram,
    to_present: Histogram,
    query_edits: u64,
    refreshed_edits: u64,
    /// Old-query work after parser acquisition but before applying input.
    pub(in crate::app) edit_prepare: SearchStage,
    /// Input, including any query or mode change and its new search.
    pub(in crate::app) edit_apply: SearchStage,
    /// Work inside the frame's existing guard, with no search-site acquisition.
    pub(in crate::app) redraw_prepare: SearchStage,
}

impl Default for SearchCounters {
    fn default() -> Self {
        Self {
            parser_wait: Histogram::new(HistogramUnit::Micros),
            parser_hold: Histogram::new(HistogramUnit::Micros),
            dispatch: Histogram::new(HistogramUnit::Micros),
            to_present: Histogram::new(HistogramUnit::Millis),
            query_edits: 0,
            refreshed_edits: 0,
            edit_prepare: Default::default(),
            edit_apply: Default::default(),
            redraw_prepare: Default::default(),
        }
    }
}

/// Take the ordinary counted lock; a counting search site shares its actual wait boundaries.
pub(in crate::app) fn search_lock_parser<'parser, Value>(
    parser: &'parser Mutex<Value>,
    site: Option<&mut Option<(Instant, Instant)>>,
) -> MutexGuard<'parser, Value> {
    lock_counted(parser, &mut Instant::now, site)
}

impl SearchCounters {
    /// Close the lock interval at release, and the whole handler after it requests the redraw.
    pub(in crate::app) fn finish_dispatch(
        &mut self,
        started: Instant,
        (before_lock, acquired): (Instant, Instant),
        released: Instant,
        edited: bool,
        refreshed: bool,
    ) {
        let finished = Instant::now();
        self.parser_wait.record_us(micros_between(before_lock, acquired));
        self.parser_hold.record_us(micros_between(acquired, released));
        self.dispatch.record_us(micros_between(started, finished));
        self.query_edits += u64::from(edited);
        self.refreshed_edits += u64::from(edited && refreshed);
    }

    /// Publish supported empty fields as zeros, so snapshots distinguish no work from missing evidence.
    // Ordering: counter loads Relaxed because each producer total is an independent observation.
    pub(super) fn append_to(&self, record: &mut CounterRecord, vt: &VtFrameStats) {
        // Combine both preparation sites only in the snapshot. Reading it never drains either source.
        let mut duration = vt.overlay_search.snapshot();
        duration.add(&self.redraw_prepare.duration);
        for (name, value) in [
            ("search_query_edits", self.query_edits),
            ("search_edits_after_refresh", self.refreshed_edits),
            ("search_edit_prepare_refreshes", self.edit_prepare.refreshes),
            ("search_edit_prepare_full_scans", self.edit_prepare.full_scans),
            ("search_edit_prepare_stamp_checks", self.edit_prepare.stamp_checks),
            ("search_edit_prepare_rebased_matches", self.edit_prepare.rebased_matches),
            ("search_edit_prepare_rows_scanned", self.edit_prepare.rows_scanned),
            ("search_edit_apply_full_scans", self.edit_apply.full_scans),
            ("search_edit_apply_rows_scanned", self.edit_apply.rows_scanned),
        ] {
            record.push_count(name, value);
        }
        let local = &self.redraw_prepare;
        for (name, value, counter) in [
            ("search_redraw_prepare_refreshes", local.refreshes, &vt.overlay_refreshes),
            ("search_redraw_prepare_full_scans", local.full_scans, &vt.overlay_full_scans),
            ("search_redraw_prepare_stamp_checks", local.stamp_checks, &vt.overlay_stamp_checks),
            (
                "search_redraw_prepare_rebased_matches",
                local.rebased_matches,
                &vt.overlay_rebased_matches,
            ),
            ("search_redraw_prepare_rows_scanned", local.rows_scanned, &vt.overlay_rows_scanned),
        ] {
            record.push_count(name, value + counter.load(Ordering::Relaxed));
        }
        for (name, histogram) in [
            ("search_edit_parser_wait", &self.parser_wait),
            ("search_edit_parser_hold", &self.parser_hold),
            ("search_edit_dispatch", &self.dispatch),
            ("search_edit_prepare", &self.edit_prepare.duration),
            ("search_edit_apply", &self.edit_apply.duration),
            ("search_redraw_prepare", &duration),
            ("search_edit_to_present", &self.to_present),
        ] {
            record.push_histogram(name, histogram.clone());
        }
    }
}

/// Complete the latest edit only when the renderer presented this pane's current search result.
/// `visible` verifies its field geometry on that frame; no clock or query digest is polled.
pub(in crate::app) fn note_search_present(
    counters: Option<&mut AppFrameCounters>,
    tab: Option<&mut TabState>,
    pane_id: u64,
    fresh_frame: bool,
    returned_at: Option<Instant>,
    visible: impl FnOnce(&SearchState) -> bool,
) {
    let (Some(counters), Some(tab), Some(ended)) = (counters, tab, returned_at) else {
        // When: counters, tab or returned_at is absent, no timed search frame can finish.
        return;
    };
    let Some((edited_pane, started)) = tab.pending_search_edit else {
        // When: pending_search_edit is empty, do not inspect the renderer's field.
        return;
    };
    if edited_pane != pane_id {
        // Another pane's grid cannot present a result for the edited pane.
        tab.pending_search_edit = None;
    } else if fresh_frame
        && tab.search.as_ref().is_some_and(|field| !field.history_pending() && visible(field))
    {
        // When: fresh_frame contains the visible search field, consume its observation only once.
        counters.search.to_present.record_us(micros_between(started, ended));
        tab.pending_search_edit = None;
    }
}
