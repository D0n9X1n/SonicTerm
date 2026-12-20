//! Cooperative history matching. Live panes use the existing VT select; only panes without
//! a producer need the process-wide transient runner. Neither queue owns a publication.

use super::frame_counters::lock_parser;
use super::pane_overlay::OverlayDemand;
use super::pane_publication::{PaneView, PublishedView};
use super::{App, PaneSignal, PaneState, UserEvent};
use parking_lot::{Condvar, Mutex, MutexGuard};
use sonicterm_grid::grid::Grid;
use sonicterm_ui::search::{HistorySearch, SearchState};
use sonicterm_vt::vt::Parser;
use std::collections::VecDeque;
use std::sync::{Arc, OnceLock, Weak};
use winit::event_loop::EventLoopProxy;

type View = PublishedView<PaneView>;
// A queued local event owns its coalescing credit. Dropping it cannot pin a pane or mailbox.
type Wake = Arc<dyn Fn(u64, Option<Arc<()>>) -> bool + Send + Sync>;
type Waiter = (Weak<Mutex<State>>, crossbeam_channel::Sender<()>);
type Release = Arc<dyn Fn(u64, u64) -> bool + Send + Sync>;

pub(super) struct Continuation {
    pub(super) view: Weak<View>,
    pub(super) scan: HistorySearch,
}

// One slot remains independent for the transient runner. A denied VT turn never waits
// on a second pane or on the UI; one capacity event retries just the denied producers.
#[derive(Default)]
struct LiveSlots {
    active: usize,
    waiting: VecDeque<Waiter>,
    retry: Option<Wake>,
}

static LIVE: Mutex<LiveSlots> =
    Mutex::new(LiveSlots { active: 0, waiting: VecDeque::new(), retry: None });

pub(super) struct LivePermit;

// Lifecycle: LivePermit decrements active before retry so another VT worker can claim the credit.
impl Drop for LivePermit {
    // Lock order: release LIVE before checking owner, then release owner before taking LIVE again.
    fn drop(&mut self) {
        let mut slots = LIVE.lock();
        slots.active -= 1;
        let retry = slots.retry.take();
        let mut waiting = slots.waiting.pop_front();
        drop(slots);
        while let Some((owner, sender)) = waiting {
            if owner.upgrade().is_some_and(|owner| std::mem::take(&mut owner.lock().live_waiting))
                && sender.try_send(()).is_ok()
            {
                // When: try_send succeeds, leave later waiters for the next permit release.
                break;
            }
            waiting = LIVE.lock().waiting.pop_front();
        }
        if let Some(retry) = retry {
            // When: retry names a waiting event loop, only shutdown can make delivery unnecessary.
            let _ = retry(0, None);
        }
    }
}

#[derive(Default)]
struct State {
    epoch: u64,
    notify: Option<Wake>,
    release: Option<Release>,
    posted: Weak<()>,
    // A test channel transports only pane ids. Retain its token until simulated dispatch.
    #[cfg(test)]
    test_notice: Option<Arc<()>>,
    waiting: bool,
    live_waiting: bool,
    // Unfinished VT work travels back with custody, never with a strong view or parser.
    handback: Option<Continuation>,
    #[cfg(test)]
    executor: Option<LocalExecutor>,
    #[cfg(test)]
    pause: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    inspect: Option<Arc<dyn Fn(usize) + Send + Sync>>,
}

impl State {
    fn return_notice(&mut self) {
        self.posted = Weak::new();
        #[cfg(test)]
        {
            self.test_notice = None;
        }
    }

    fn consume_notice(&mut self, notice: Option<&Arc<()>>) {
        // A late event may observe a replacement, but must not release its outstanding credit.
        if notice.is_some_and(|token| self.posted.as_ptr() == Arc::as_ptr(token)) {
            self.return_notice();
        }
        #[cfg(test)]
        if notice.is_none() && self.test_notice.is_some() {
            self.return_notice();
        }
    }

    fn advance_search_epoch(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("search identity exhausted");
        self.waiting = false;
        // A detached owner may consume its last event without a registry entry.
        self.return_notice();
    }
}

/// Revocation is independent of Arc liveness: a renderer can retain an obsolete request.
#[derive(Default, Clone)]
pub(super) struct SearchJobs {
    state: Arc<Mutex<State>>,
}

impl SearchJobs {
    pub(super) fn bind(&self, proxy: Option<&EventLoopProxy<UserEvent>>) {
        if let Some(proxy) = proxy {
            let mut state = self.state.lock();
            state.notify.get_or_insert_with(|| {
                let proxy = proxy.clone();
                Arc::new(move |pane_id, notice| {
                    proxy.send_event(UserEvent::SearchReady { pane_id, notice }).is_ok()
                })
            });
            state.release.get_or_insert_with(|| {
                let proxy = proxy.clone();
                Arc::new(move |pane_id, ticket| {
                    proxy.send_event(UserEvent::LocalViewReleased { pane_id, ticket }).is_ok()
                })
            });
        }
    }

    // Lock order: take state before LIVE; permit release drops LIVE before notifying the owner.
    pub(super) fn admit_live(&self, sender: &crossbeam_channel::Sender<()>) -> Option<LivePermit> {
        let mut state = self.state.lock();
        let mut slots = LIVE.lock();
        if slots.active >= 3 {
            // When: active has reached the live bound, the next release grants a retry event.
            let owner = Arc::downgrade(&self.state);
            if !state.live_waiting && slots.waiting.len() < 64 {
                slots.waiting.push_back((owner, sender.clone()));
            } else if let Some(notify) = &state.notify {
                // When: notify is available, one overflow event covers the remaining waiters.
                slots.retry = Some(Arc::clone(notify));
            }
            state.live_waiting = true;
            return None;
        }
        state.live_waiting = false;
        slots.active += 1;
        Some(LivePermit)
    }

    // A test producer or embedded endpoint may have no native loop. Its supplied callback
    // receives the same publication; a native search never consumes a PTY output token.
    pub(super) fn notify_live(&self, pane_id: u64, fallback: impl FnOnce()) {
        let notify = self.state.lock().notify.clone();
        if let Some(send) = notify {
            // When: notify targets a native loop, a closed receiver needs no fallback output.
            let _ = send(pane_id, None);
        } else {
            // When: notify is absent, the endpoint's callback is its only delivery mechanism.
            fallback();
        }
    }

    pub(super) fn cancel(&self) {
        let mut state = self.state.lock();
        state.advance_search_epoch();
        state.live_waiting = false;
        state.handback = None;
    }

    /// Preserve the current continuation across VT exit, including a viewport already accepted.
    pub(super) fn hand_back(
        &self,
        pending: Continuation,
        producer: &super::pane_publication::ViewProducer<PaneView>,
    ) -> Option<(u64, Wake)> {
        let mut state = self.state.lock();
        let view = pending.view.upgrade()?;
        producer.current_search(view.request()).then_some(())?;
        let id = view.payload.overlay.as_ref()?.search_pane();
        state.handback = Some(pending);
        Some((id, state.notify.clone()?))
    }

    fn executor(&self) -> LocalExecutor {
        #[cfg(test)]
        if let Some(executor) = self.state.lock().executor.clone() {
            // When: executor is injected, isolate queue capacity and worker shutdown.
            return executor;
        }
        static LOCAL: OnceLock<LocalExecutor> = OnceLock::new();
        LOCAL.get_or_init(LocalExecutor::default).clone()
    }

    pub(super) fn schedule(&self, view: &Arc<View>, pane: &PaneState) {
        let Some(overlay) =
            view.payload.overlay.as_ref().filter(|overlay| overlay.has_pending_search())
        else {
            // When: overlay has no pending search, idle panes must never start an executor.
            return;
        };
        let id = overlay.search_pane();
        let (epoch, scan) = {
            let mut state = self.state.lock();
            let resumed = state
                .handback
                .as_ref()
                .is_some_and(|pending| pending.view.as_ptr() == Arc::as_ptr(view));
            if !resumed && overlay.search_seed().is_none() {
                // When: search_seed is already consumed, a local continuation owns the visible result.
                return;
            }
            state.advance_search_epoch();
            let scan = state.handback.take().filter(|_| resumed).map(|pending| pending.scan);
            (state.epoch, scan)
        };
        self.executor().submit(Job {
            id,
            epoch,
            owner: Arc::downgrade(&self.state),
            parser: Arc::downgrade(&pane.parser),
            signal: Arc::downgrade(&pane.change_signal),
            view: Arc::downgrade(view),
            scan,
        });
    }

    #[cfg(test)]
    pub(super) fn inspect_segments(&self, inspect: impl Fn(usize) + Send + Sync + 'static) {
        self.state.lock().inspect = Some(Arc::new(inspect));
    }

    #[cfg(test)]
    pub(super) fn install_test_executor(
        &self,
        executor: LocalExecutor,
        pause: impl FnOnce() + Send + 'static,
        notify: impl Fn(u64) -> bool + Send + Sync + 'static,
    ) {
        let mut state = self.state.lock();
        state.executor = Some(executor);
        state.pause = Some(Box::new(pause));
        state.notify = Some(Arc::new(move |id, _notice| notify(id)));
    }
}

/// Compile the matcher and visit only the captured viewport, with no live-store guard.
pub(super) fn start(
    view: &PaneView,
    demand: &OverlayDemand,
    cancelled: impl FnMut() -> bool,
) -> Option<(HistorySearch, SearchState)> {
    let (_, field) = view.overlay.as_ref()?.search_seed()?;
    let timing = demand.stats().map(|stats| (stats, std::time::Instant::now()));
    let mut scan = HistorySearch::new(field, &view.grid);
    let visible = scan.visible(&view.grid, cancelled);
    if let Some((stats, started)) = timing {
        stats.note_history_turn(field.work(), field.stamp_checks(), started, scan.state(), true);
    }
    Some((scan, visible?))
}

/// Freeze under a bounded borrow and release fairly before examining any character.
pub(super) fn step(
    scan: &mut HistorySearch,
    view: &PaneView,
    demand: Option<&OverlayDemand>,
    parser: &Mutex<Parser>,
    jobs: &SearchJobs,
    cancel: impl FnMut() -> bool,
) -> bool {
    let timing = demand.and_then(OverlayDemand::stats).map(|stats| {
        (stats, scan.state().work(), scan.state().stamp_checks(), std::time::Instant::now())
    });
    if scan.merge_retained() {
        // When: merge_retained copied a certified interval, yield without a parser borrow.
        if let Some((stats, before, checks, started)) = timing {
            stats.note_history_turn(before, checks, started, scan.state(), false);
        }
        return true;
    }
    let Some((first, end)) = scan.next_range() else {
        // When: next_range is exhausted, there is no remaining parser work.
        return true;
    };
    let mut guard = lock_parser(parser);
    let rows = guard.grid_mut().freeze_search_rows(&view.grid, first, end);
    MutexGuard::unlock_fair(guard);
    let Some(rows) = rows else {
        // When: rows disappeared or the revision changed, no part of this scan can complete.
        return false;
    };
    jobs.inspect(rows.len());
    let timing =
        timing.map(|(stats, before, checks, _)| (stats, before, checks, std::time::Instant::now()));
    let accepted = scan.consume(&rows, cancel);
    if let Some((stats, before, checks, started)) = timing {
        stats.note_history_turn(before, checks, started, scan.state(), false);
    }
    accepted
}

impl SearchJobs {
    fn inspect(&self, _count: usize) {
        #[cfg(test)]
        {
            let inspect = self.state.lock().inspect.clone();
            if let Some(inspect) = inspect {
                inspect(_count);
            }
        }
    }
}

struct Job {
    id: u64,
    epoch: u64,
    owner: Weak<Mutex<State>>,
    parser: Weak<Mutex<Parser>>,
    signal: Weak<PaneSignal>,
    view: Weak<View>,
    scan: Option<HistorySearch>,
}

impl Job {
    fn current(&self) -> bool {
        self.owner.upgrade().is_some_and(|owner| owner.lock().epoch == self.epoch)
    }

    // A capture or dirty receipt can have lost a nonblocking parser probe to this job.
    fn released(&self) {
        if let Some(signal) = self.signal.upgrade() {
            signal.reader_released(|ticket| {
                let release = self.owner.upgrade().and_then(|owner| owner.lock().release.clone());
                release.is_some_and(|send| send(self.id, ticket))
            });
        }
    }

    fn publish(&self, view: &View, result: SearchState) {
        let Some(owner) = self.owner.upgrade() else {
            // When: owner has retired, a held grid cannot revive its search.
            return;
        };
        let mut state = owner.lock();
        if state.epoch != self.epoch {
            // When: epoch changed during matching, leave the replacement's slot untouched.
            return;
        }
        view.payload.overlay.as_ref().unwrap().publish_search(result);
        if state.posted.strong_count() != 0 {
            // When: posted still has a receiver, it will read the newest progress under this mutex.
            return;
        }
        let Some(notify) = state.notify.clone() else {
            // When: notify is absent, an embedded reader consumes the overlay directly.
            return;
        };
        let notice = Arc::new(());
        state.posted = Arc::downgrade(&notice);
        #[cfg(test)]
        if state.executor.is_some() {
            state.test_notice = Some(Arc::clone(&notice));
        }
        drop(state);
        if !notify(self.id, Some(notice)) {
            let mut state = owner.lock();
            if state.epoch == self.epoch {
                state.return_notice();
            }
        }
    }

    // One turn is one viewport or one bounded offscreen loan. The queue stores weak identities
    // even while a paused test or an expensive matcher outlives the event-loop owner.
    // Lock order: release state before borrowing parser, then drop parser before posting progress.
    fn turn(&mut self) -> Option<()> {
        let jobs = SearchJobs { state: self.owner.upgrade()? };
        #[cfg(test)]
        {
            let pause = jobs.state.lock().pause.take();
            if let Some(pause) = pause {
                pause();
            }
        }
        self.current().then_some(())?;
        let view = self.view.upgrade()?;
        let parser = self.parser.upgrade()?;
        let scan = if let Some(mut scan) = self.scan.take() {
            let accepted = step(
                &mut scan,
                &view.payload,
                view.request().overlay.as_deref(),
                &parser,
                &jobs,
                || !self.current(),
            );
            self.released();
            accepted.then_some(())?;
            scan
        } else {
            // When: scan has no continuation, publish this exact viewport before the history pass.
            let (scan, visible) =
                start(&view.payload, view.request().overlay.as_deref()?, || !self.current())?;
            if scan.has_work() {
                self.publish(&view, visible);
            }
            scan
        };
        if !scan.has_work() {
            // When: has_work is false, verify the final revision after matching off-lock.
            let result = scan.finish();
            let current = view.payload.grid.matches_search(lock_parser(&parser).grid());
            self.released();
            if current {
                self.publish(&view, result);
            }
            return None;
        }
        self.scan = Some(scan);
        Some(())
    }
}

#[derive(Default)]
struct Queue {
    running: bool,
    pending: VecDeque<Job>,
    // One wake for the UI to resubmit overflow from the panes' own current publications.
    deferred: Option<Wake>,
}

#[derive(Default)]
struct Runner {
    queue: Mutex<Queue>,
    idle: Condvar,
}

#[derive(Clone, Default)]
pub(super) struct LocalExecutor(Arc<Runner>);

impl LocalExecutor {
    #[cfg(test)]
    pub(super) fn idle(&self) -> bool {
        !self.0.queue.lock().running
    }

    #[cfg(test)]
    pub(super) fn queued(&self) -> usize {
        self.0.queue.lock().pending.len()
    }

    #[cfg(test)]
    pub(super) fn wait_idle(&self) {
        let mut queue = self.0.queue.lock();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while queue.running {
            assert!(!self.0.idle.wait_until(&mut queue, end).timed_out());
        }
    }

    // The queue precedes owner only on overflow; schedule releases owner before submit.
    fn submit(&self, job: Job) {
        let mut queue = self.0.queue.lock();
        queue.pending.retain(|old| !old.owner.ptr_eq(&job.owner) && old.owner.strong_count() != 0);
        if queue.pending.len() >= 63 {
            // When: pending reaches the process bound, defer admission until the UI receives credit.
            if let Some(owner) = job.owner.upgrade() {
                let mut state = owner.lock();
                state.waiting = true;
                if let Some(scan) = job.scan {
                    state.handback = Some(Continuation { view: job.view, scan });
                }
                if let Some(notify) = &state.notify {
                    queue.deferred = Some(Arc::clone(notify));
                }
            }
            return;
        }
        queue.pending.push_back(job);
        if !queue.running {
            queue.running = true;
            let runner = self.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("sonicterm-search".into())
                .spawn(move || runner.run())
            {
                tracing::warn!(%error, "unable to start history search");
                queue.running = false;
                queue.pending.clear();
                self.0.idle.notify_all();
            }
        }
    }

    fn run(self) {
        loop {
            let mut queue = self.0.queue.lock();
            let Some(mut job) = queue.pending.pop_front() else {
                // When: pending is empty, release the runner under the same lock that admits jobs.
                queue.running = false;
                let deferred = queue.deferred.take();
                self.0.idle.notify_all();
                drop(queue);
                if let Some(notify) = deferred {
                    // When: deferred has a receiver, id zero requests admission only; ignore a closed loop.
                    let _ = notify(0, None);
                }
                return;
            };
            let deferred = if queue.pending.len() < 62 {
                queue.deferred.take()
            } else {
                // When: pending still needs its spare continuation slot, defer the admission wake.
                None
            };
            drop(queue);
            if let Some(notify) = deferred {
                // When: deferred holds a capacity wake, a closed receiver needs no resubmission.
                let _ = notify(0, None);
            }
            // An unwinding matcher must not strand running=true or block unrelated panes.
            let turn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.turn()));
            if turn.is_err() {
                tracing::warn!("history search stopped while matching");
            }
            if matches!(turn, Ok(Some(()))) && job.current() {
                let mut queue = self.0.queue.lock();
                if !queue.pending.iter().any(|other| other.owner.ptr_eq(&job.owner)) {
                    queue.pending.push_back(job);
                }
            }
        }
    }
}

impl PaneState {
    // A matching display key alone does not suffice after query replacement or hide/show.
    fn search_view(&self) -> Option<&Arc<View>> {
        let view = self.display_view()?;
        let request = self.publication.requested_view()?;
        (view.key() == self.display_key() && request.as_ptr() == Arc::as_ptr(view.request()))
            .then_some(view)
    }

    /// Input alone may reuse an installed prefix before a subsequent edit. The renderer
    /// instead validates its immutable entry through apply_active_overlay.
    pub(super) fn adopt_edit_prefix(&self, field: &mut SearchState, grid: &Grid, top: u64) {
        if field.query.is_empty() {
            // When: query is empty, no published ranges or pending matcher can contribute.
            return;
        }
        if let Some(overlay) = self
            .search_view()
            .filter(|view| {
                view.payload.grid.view_top_abs() == top && view.payload.grid.matches_search(grid)
            })
            .and_then(|view| view.payload.overlay.as_ref())
        {
            // When: overlay rejects a superseded edit, the next edit cannot use that prefix.
            let _ = overlay.apply_search(field, top);
        }
    }

    fn retry_search(&self) {
        let (local, live) = {
            let mut state = self.search_jobs.state.lock();
            (std::mem::take(&mut state.waiting), std::mem::take(&mut state.live_waiting))
        };
        if live {
            self.publication.resume_search();
        }
        if let Some(view) = self.search_view().filter(|_| local && !self.view_producer.is_empty()) {
            self.search_jobs.schedule(view, self);
        }
    }
}

pub(super) struct SearchEvent {
    pub(super) pane_id: u64,
    pub(super) notice: Option<Arc<()>>,
}

#[cfg(test)]
impl From<u64> for SearchEvent {
    fn from(pane_id: u64) -> Self {
        Self { pane_id, notice: None }
    }
}

impl App {
    /// A wake grants no authority: only the current visible owner's exact publication may apply.
    pub(super) fn history_search_ready(&mut self, event: impl Into<SearchEvent>) {
        let SearchEvent { pane_id, notice } = event.into();
        if pane_id == 0 {
            // When: pane_id is the capacity wake, retry only panes denied admission.
            for window in self.registry.windows.values() {
                for pane in window.panes.values() {
                    pane.retry_search();
                }
            }
            return;
        }
        let Some(owner) = self.registry.window_of_pane(pane_id) else {
            // When: pane_id is detached, dropping notice returns its credit without an owner lookup.
            return;
        };
        let window = self.registry.windows.get_mut(&owner).expect("pane has a window");
        // Live producers publish through the ordinary one-credit display slot. A local
        // producer has already installed the immutable viewport before submitting work.
        if window.hidden || window.redraw.native_occluded || window.redraw.backend_occluded {
            // When: hidden or occluded windows have withdrawn demand, a late wake grants no credit.
            window.panes[&pane_id].search_jobs.state.lock().consume_notice(notice.as_ref());
            return;
        }
        window.validate_thumb();
        let adopted = window.panes[&pane_id].publication.has_ready()
            && window.adopt_pane_view_at(pane_id, std::time::Instant::now());
        let pane = &window.panes[&pane_id];
        let handback =
            !pane.view_producer.is_empty() && pane.search_jobs.state.lock().handback.is_some();
        if let Some(view) = pane.search_view().filter(|_| handback) {
            pane.search_jobs.schedule(view, pane);
        }
        let mut state = pane.search_jobs.state.lock();
        state.consume_notice(notice.as_ref());
        let active = window.tabs.active_index();
        let field = window
            .tab_states
            .get_mut(active)
            .filter(|tab| tab.active_pane == pane_id)
            .and_then(|tab| tab.search.as_mut());
        // A live display may be staged while the loop withholds redraw. Only explicit navigation
        // consumes a live revision here; otherwise the projected draw owns adoption.
        let mut viewport = None;
        let applied = field
            .filter(|field| !pane.view_producer.is_empty() || field.navigation_waiting())
            .is_some_and(|field| {
                let Some(view) = pane.search_view() else {
                    // When: search_view no longer names this pane, discard the notification.
                    return false;
                };
                let grid = &view.payload.grid;
                let top = grid.view_top_abs();
                if !view
                    .payload
                    .overlay
                    .as_ref()
                    .is_some_and(|overlay| overlay.apply_search(field, top))
                {
                    // When: apply_search rejects stale query identity, navigation must remain unchanged.
                    return false;
                }
                viewport = super::search_handle::replay_navigation(field, grid);
                true
            });
        drop(state);
        if let Some((baseline, target)) = viewport {
            window
                .panes
                .get_mut(&pane_id)
                .expect("active search pane")
                .set_viewport_top_at(baseline, target);
        }
        if adopted || applied {
            self.request_owner_redraw(owner, super::redraw::RedrawCause::Expose);
        }
    }
}
