//! Visible-only frame ownership shared by the main and child adapters.
//! Native draws consume installed text. Guarded acquisition is a test oracle only.

#![forbid(unsafe_code)]

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

#[cfg(test)]
use parking_lot::{Mutex, MutexGuard};
use sonicterm_render_model::AckReceipt;
#[cfg(test)]
use sonicterm_render_model::{FrameSource, PaneRender};
use sonicterm_ui::pane::Rect;
#[cfg(test)]
use sonicterm_vt::vt::Parser;
use winit::window::WindowId;

#[cfg(test)]
use super::viewport_anchor::{reconcile_held_viewports, FrameViewports, ViewportAnchor};
use super::{frame_projection::ProjectedPane, App, WindowState};

/// Event-loop-owned topology failures, never a reason to retry on a timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayoutInvalid {
    MissingTabState,
    DuplicatePane(u64),
    MissingPane(u64),
    ActiveNotLeaf(u64),
    ZoomDisagrees(u64),
    VisibleDisagrees,
}

/// A collection that cannot assemble a complete visible frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameUnavailable {
    /// Closing or reaped window/tab: silent skip.
    NoLayout,
    /// Broken event-loop topology: skip all assembly, no contention deadline.
    StructuralInvalid(LayoutInvalid),
    /// A busy visible image store arms the native contention floor.
    Contended { pane_id: u64, images: bool },
}

/// Why one collection missed, for its window's counters. The kinds are disjoint, so their sum is
/// the collection's failures.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MissKind {
    /// A parser was probed and not obtained, or obtained only after the deadline.
    Parser,
    /// The shared deadline had already passed before this pane's parser was probed.
    BudgetExpired,
    /// Every parser was held but an image store was busy.
    Images,
}

/// What one collection attempt measured, read by its caller for the window's counters.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct CollectionNote {
    /// Time spent taking parsers: from the first acquisition to the last guard or the miss, in us.
    pub(super) parser_wait_us: u64,
    /// The miss and the visible-pane order index (layout order) of the pane it happened on.
    pub(super) miss: Option<(usize, MissKind)>,
}

// Common threshold for slow worker sections and the guarded test oracle.
#[cfg(any(test, feature = "perf-counters"))]
use std::time::Duration;
#[cfg(any(test, feature = "perf-counters"))]
pub(super) const COLLECTION_LOCK_BUDGET: Duration = Duration::from_millis(2);

#[cfg(test)]
pub(super) trait ParserAcquire {
    /// The current instant on the clock the deadline was taken from.
    fn now(&self) -> Instant;
    /// Take the parser only if it is free right now.
    fn probe<'a>(&self, pane_id: u64, parser: &'a Mutex<Parser>) -> Option<MutexGuard<'a, Parser>>;
    /// A scripted clock may advance between a failed probe and its bounded wait.
    fn after_failed_probe(&self, pane_id: u64);
    /// Wait for the parser until `deadline`, parking so a fair release can hand it over.
    fn wait_until<'a>(
        &self,
        pane_id: u64,
        parser: &'a Mutex<Parser>,
        deadline: Instant,
    ) -> Option<MutexGuard<'a, Parser>>;
}

/// The real-mutex oracle: parking_lot's mutex and `Instant::now`.
#[cfg(test)]
pub(super) struct TimedParserAcquire;

#[cfg(test)]
impl ParserAcquire for TimedParserAcquire {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn probe<'a>(
        &self,
        _pane_id: u64,
        parser: &'a Mutex<Parser>,
    ) -> Option<MutexGuard<'a, Parser>> {
        #[cfg(any(test, feature = "test-support"))]
        super::invariants::parser_attempt();
        parser.try_lock()
    }

    fn after_failed_probe(&self, _pane_id: u64) {}

    fn wait_until<'a>(
        &self,
        _pane_id: u64,
        parser: &'a Mutex<Parser>,
        deadline: Instant,
    ) -> Option<MutexGuard<'a, Parser>> {
        #[cfg(any(test, feature = "test-support"))]
        super::invariants::parser_attempt();
        parser.try_lock_until(deadline)
    }
}

/// Validated layout order and the active pane's actual position within it.
#[derive(Debug)]
struct VisibleLayout {
    rects: Vec<(u64, Rect)>,
    active_pos: usize,
}

/// Immutable owned handles and event-loop viewport metadata for one visible pane.
#[cfg(test)]
struct VisibleSource {
    id: u64,
    rect: Rect,
    parser: Arc<Mutex<Parser>>,
    images: Arc<super::media::InlineImageStore>,
    viewport_top_abs: Option<u64>,
    viewport_anchor: ViewportAnchor,
}

/// Source handles own the mutexes for the entire lifetime of the borrowed guards.
#[cfg(test)]
pub(super) struct VisibleFrameSources {
    entries: Vec<VisibleSource>,
    /// The App's custody totals when it counts; then a collection times its guard custody and dispatch.
    counted: Option<Arc<super::guard_custody::CustodyTotals>>,
    /// The App's UI span store when it counts; then a collection records each parser guard it holds.
    spans: Option<super::guard_correlation::SharedSpanStore>,
    pub(super) tab_index: usize,
    pub(super) active_pos: usize,
    /// The last collection's measurement; its caller takes it into the window's counters.
    note: std::cell::Cell<Option<CollectionNote>>,
    image_visits: std::cell::RefCell<Vec<u64>>,
    image_clones: std::cell::RefCell<Vec<(u64, usize)>>,
}

/// One parser guard per validated visible pane, in layout order.
#[cfg(test)]
pub(super) type ParserGuards<'a> = Vec<(u64, MutexGuard<'a, Parser>, Rect)>;

/// Guarded visible grids and separately sampled media; never a copied-grid frame.
#[cfg(test)]
pub(super) struct HeldVisibleFrame<'a, S = ()> {
    pub(super) snapshot: S,
    pub(super) guards: ParserGuards<'a>,
    /// The frame's guard custody when its App counts; declared after `guards`, so it records after them.
    pub(super) custody: Option<super::guard_custody::GuardCustody>,
    /// The frame's dispatch interval when its App counts.
    pub(super) dispatch: Option<super::guard_custody::DispatchClock>,
    pub(super) images: Vec<super::media::MediaSnapshot>,
}

/// Both collectors must validate the entire active tab before borrowing any visible pane.
fn visit_visible_layout<Value>(
    window: &WindowState,
    outer: Rect,
    visit: impl FnOnce(&super::tab_tree::CachedLayout) -> Value,
) -> Result<Value, FrameUnavailable> {
    if window.tabs.active().is_none() {
        // When: `window.tabs.active()` is absent, closing/reaping requires a silent skip.
        return Err(FrameUnavailable::NoLayout);
    }
    let tab = window
        .tab_states
        .get(window.tabs.active_index())
        .ok_or(FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingTabState))?;
    let exists = |id| window.panes.contains_key(&id);
    let compute = |tree: &sonicterm_ui::pane::PaneTree, buffers| {
        let super::tab_tree::LayoutBuffers { mut leaves, mut rects } = buffers;
        tree.for_each_leaf(&mut |id| leaves.push(id));
        tree.fill_layout(outer, &mut rects);
        let valid =
            validate_layout(&leaves, rects, tab.active_pane, tree.zoomed_pane_id(), exists)?;
        Ok(super::tab_tree::CachedLayout::new(leaves, valid.rects, valid.active_pos))
    };
    tab.tree
        .visit_validated_layout(
            outer,
            tab.active_pane,
            window.panes.membership_revision(),
            exists,
            compute,
            visit,
        )
        .map_err(FrameUnavailable::StructuralInvalid)
}

/// A frame lease owns only immutable publications. It cannot reach either producer lock.
pub(super) struct DisplayFrame {
    tab_id: sonicterm_ui::tabs::TabId,
    activation: u64,
    topology: u64,
    tree_revision: u64,
    outer: Rect,
    pub(super) entries: layout::Entries,
    entry_home: Option<std::rc::Rc<layout::EntryHome>>,
    pub(super) active_pos: usize,
    pub(super) tab_index: usize,
}

pub(super) struct DisplayEntry {
    pub(super) id: u64,
    pub(super) rect: Rect,
    pub(super) view: Arc<super::pane_publication::PublishedView<super::pane_publication::PaneView>>,
}

impl DisplayFrame {
    /// Capture the committed slots in draw order. A pending seed or incompatible transition
    /// needs an owner publication, not a lock retry or a frame assembled from a subset.
    pub(super) fn capture(
        window: &WindowState,
        outer: Rect,
    ) -> Result<Option<Self>, FrameUnavailable> {
        visit_visible_layout(window, outer, |layout| {
            // Build the lease first so a missing tail also returns empty storage.
            let tab_index = window.tabs.active_index();
            let (entries, entry_home) = layout::take_entries(window, layout.rects.len());
            let mut frame = Self {
                tab_id: window.tabs.active()?.id,
                activation: window.tabs.activation(),
                topology: window.redraw.cause_generation(super::redraw::RedrawCause::Topology),
                tree_revision: window.tab_states[tab_index].tree.revision(),
                outer,
                entries,
                entry_home,
                active_pos: layout.active_pos,
                tab_index,
            };
            for &(id, rect) in &layout.rects {
                let pane = window.panes.get(&id)?;
                let view = pane.display_view()?;
                // New output alone never disqualifies the committed rows. A UI change must not
                // combine a superseded projection with a new layout, style or viewport.
                if view.key() != pane.display_key() {
                    // When: display_key is staged, the next compatible publication owns the wake.
                    return None;
                }
                frame.entries.push(DisplayEntry { id, rect, view: Arc::clone(view) });
            }
            Some(frame)
        })
    }
}

impl DisplayEntry {
    /// Staged UI writes can keep the same Arc; newer output can keep the same key.
    fn current(&self, pane: &super::PaneState) -> bool {
        self.view.key() == pane.display_key()
            && pane.display_view().is_some_and(|view| Arc::ptr_eq(view, &self.view))
    }
}

// Two inline tickets cover a common split while bounding stack use for these large entries.
type ProjectedPanes<'view> = smallvec::SmallVec<[ProjectedPane<'view>; 2]>;

impl DisplayFrame {
    /// Tab and pointer-focus round trips can restore the same rectangles without changing the tree.
    fn layout_current(&self, window: &WindowState) -> bool {
        self.activation == window.tabs.activation()
            && self.topology == window.redraw.cause_generation(super::redraw::RedrawCause::Topology)
            && self.tab_index == window.tabs.active_index()
            && window.tabs.active().is_some_and(|tab| tab.id == self.tab_id)
            && window.tab_states.get(self.tab_index).is_some_and(|tab| {
                tab.tree.revision() == self.tree_revision
                    && self
                        .entries
                        .get(self.active_pos)
                        .is_some_and(|entry| entry.id == tab.active_pane)
            })
            && window
                .renderer
                .as_ref()
                .is_none_or(|renderer| App::pane_area(renderer) == self.outer)
    }

    /// Both pacing and assembly must name the same current layout and publications.
    pub(super) fn is_current(&self, window: &WindowState) -> bool {
        self.layout_current(window)
            && self
                .entries
                .iter()
                .all(|entry| window.panes.get(&entry.id).is_some_and(|pane| entry.current(pane)))
    }

    /// Check every binding and ledger before adopting overlays or revoking any sibling ticket.
    fn can_project(&self, window: &WindowState) -> bool {
        self.layout_current(window)
            && self.entries.iter().enumerate().all(|(index, entry)| {
                window.panes.get(&entry.id).is_some_and(|pane| {
                    entry.current(pane)
                        && pane.display.damage.can_begin(index, entry.id, &entry.view)
                })
            })
    }

    /// Start every visible ledger together, including for callers outside the redraw bridge.
    pub(super) fn project(&self, window: &mut WindowState) -> Option<ProjectedPanes<'_>> {
        if !self.can_project(window) {
            // When: can_project rejects any pane, leave every outstanding attempt intact.
            return None;
        }
        let mut projected = ProjectedPanes::with_capacity(self.entries.len());
        for (index, entry) in self.entries.iter().enumerate() {
            let pane = window.panes.get_mut(&entry.id)?;
            let damage = &mut pane.display.damage;
            projected.push(ProjectedPane::begin(index, entry.id, entry.rect, &entry.view, damage)?);
        }
        Some(projected)
    }

    /// The renderer emits a sparse, ordered subset. Reject malformed bindings before spending
    /// any credit, then settle each still-current publication without reading live terminal data.
    /// Return whether the active ticket was accepted, including partial row coverage.
    pub(super) fn settle_projected(
        &self,
        window: &mut WindowState,
        projected: ProjectedPanes<'_>,
        outcome: super::redraw::FrameSettlement,
        mut receipts: Vec<AckReceipt>,
        mut post: impl FnMut(u64, u64) -> bool,
    ) -> bool {
        use super::frame_damage::ReceiptCoverage;
        if outcome != super::redraw::FrameSettlement::Presented
            || !self.layout_current(window)
            || projected.len() != self.entries.len()
            || !projected.iter().zip(&self.entries).all(|(pane, entry)| pane.belongs_to(entry))
            || !receipts.is_sorted_by(|left, right| left.index < right.index)
            || !receipts.iter().all(|receipt| {
                projected.get(receipt.index).is_some_and(|pane| pane.ticket.matches(receipt))
            })
        {
            // When: outcome lacks a presentation or receipts do not name this layout, retain all damage.
            return false;
        }
        let mut active_accepted = false;
        let mut drawn = receipts.drain(..).peekable();
        for (index, projected) in projected.into_iter().enumerate() {
            let Some(receipt) = drawn.next_if(|receipt| receipt.index == index) else {
                // When: no receipt names this index, a clipped or skipped pane earned no credit.
                continue;
            };
            let entry = &self.entries[index];
            let Some(pane) = window.panes.get_mut(&entry.id).filter(|pane| entry.current(pane))
            else {
                // When: entry is no longer current, its replacement cannot inherit the old receipt.
                continue;
            };
            let coverage = pane.publication.settle_damage(
                index,
                entry.id,
                &mut pane.display.damage,
                projected.ticket,
                outcome,
                receipt,
            );
            if let ReceiptCoverage::Complete { output_generation } = coverage {
                pane.observed_output_generation =
                    pane.observed_output_generation.max(output_generation);
            }
            if coverage != ReceiptCoverage::Rejected {
                active_accepted |= index == self.active_pos;
                pane.schedule_local_clearance(|ticket| post(entry.id, ticket));
            }
        }
        drop(drawn);
        if let Some(renderer) = window.renderer.as_mut() {
            renderer.recycle_receipts(receipts);
        }
        active_accepted
    }
}

#[cfg(test)]
impl VisibleFrameSources {
    /// Capture only visible owned handles after the complete id-only layout validation.
    fn capture(window: &WindowState, outer: Rect) -> Result<Self, FrameUnavailable> {
        let tab_index = window.tabs.active_index();
        let (entries, active_pos) = visit_visible_layout(window, outer, |layout| {
            let mut entries = Vec::with_capacity(layout.rects.len());
            for (id, rect) in &layout.rects {
                // Lookup is exact, not filter_map: a missing pane never becomes a partial frame.
                let pane = window
                    .panes
                    .get(id)
                    .ok_or(FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingPane(*id)))?;
                entries.push(VisibleSource {
                    id: *id,
                    rect: *rect,
                    parser: Arc::clone(&pane.parser),
                    images: Arc::clone(&pane.inline_images),
                    viewport_top_abs: pane.viewport_top_abs,
                    viewport_anchor: pane.viewport_anchor,
                });
            }
            Ok::<_, FrameUnavailable>((entries, layout.active_pos))
        })??;
        Ok(Self {
            entries,
            counted: None,
            spans: None,
            tab_index,
            active_pos,
            note: std::cell::Cell::new(None),
            image_visits: Default::default(),
            image_clones: Default::default(),
        })
    }

    /// The last collection's measurement, once; `None` before a collection or after it was taken.
    pub(super) fn take_note(&self) -> Option<CollectionNote> {
        self.note.take()
    }

    /// The validated active pane; its index is not assumed to be zero.
    pub(super) fn active_id(&self) -> u64 {
        self.entries[self.active_pos].id
    }

    /// Lend captured logical rectangles in layout order without cloning handles or taking locks.
    pub(super) fn scrollbar_rects(
        &self,
    ) -> impl ExactSizeIterator<Item = (u64, f32, f32, f32, f32)> + Clone + '_ {
        self.entries.iter().map(|entry| {
            let rect = entry.rect;
            (entry.id, rect.x, rect.y, rect.w, rect.h)
        })
    }

    /// The guarded oracle captures scheduler identity before the first shared-deadline lock.
    pub(super) fn try_collect<S>(
        &self,
        before_first_lock: impl FnOnce() -> S,
    ) -> Result<HeldVisibleFrame<'_, S>, FrameUnavailable> {
        self.try_collect_with(&TimedParserAcquire, COLLECTION_LOCK_BUDGET, before_first_lock)
    }

    /// [`Self::try_collect`] with an explicit parser acquisition and budget, the seam its tests drive.
    // Lock order: parser then images or a brief UI store borrow on a miss. Tests also borrow
    // image_visits then image_clones briefly.
    pub(super) fn try_collect_with<S>(
        &self,
        acquire: &impl ParserAcquire,
        budget: Duration,
        before_first_lock: impl FnOnce() -> S,
    ) -> Result<HeldVisibleFrame<'_, S>, FrameUnavailable> {
        let snapshot = before_first_lock();
        // One absolute deadline for every visible parser: a later pane gets only what remains.
        let started = acquire.now();
        let deadline = started + budget;
        // The parser wait and the note are diagnostics: measured only while the App counts, so a
        // counters-off collection reads the clock exactly as the deadline needs and no more.
        let measuring = self.counted.is_some();
        let waited_us = || {
            measuring.then(|| {
                u64::try_from(acquire.now().saturating_duration_since(started).as_micros())
                    .unwrap_or(u64::MAX)
            })
        };
        let note = |parser_wait_us: Option<u64>, miss: Option<(usize, MissKind)>| {
            // Only a counting App measured `parser_wait_us`, so only it leaves a note.
            if let Some(parser_wait_us) = parser_wait_us {
                self.note.set(Some(CollectionNote { parser_wait_us, miss }));
            }
        };
        // The span collection's identity is issued before the first acquisition, with no lock taken; declared
        // first, so it drops last, after every guard and the custody that closes it.
        let mut collection =
            self.spans.as_ref().map(super::guard_correlation::SpanCollection::open);
        // Custody and dispatch start at the first guard acquired, and only when the App counts. Declared
        // before `guards`, so an unwind drops every guard before the timing records.
        let mut timing: Option<(
            super::guard_custody::GuardCustody,
            super::guard_custody::DispatchClock,
        )> = None;
        #[cfg(feature = "perf-counters")]
        let sequence = collection.as_ref().and_then(|current| current.sequence());
        let mut guards = Vec::with_capacity(self.entries.len());
        for (index, entry) in self.entries.iter().enumerate() {
            let parser = match acquire_parser(acquire, entry.id, &entry.parser, deadline) {
                Ok(parser) => parser,
                Err(failure) => {
                    // When: a parser is contended, retain the observation before releasing earlier guards.
                    // Only the opt-in timeout case needs one extra clock read.
                    #[cfg(feature = "perf-counters")]
                    if let Some(store) = &self.spans {
                        if let Some(misses) = store.borrow_mut().misses.as_mut() {
                            let end = failure.end.unwrap_or_else(|| acquire.now());
                            misses.note(
                                sequence,
                                entry.id,
                                failure.start,
                                deadline,
                                end,
                                failure.subtype,
                            );
                        }
                    }
                    drop(guards);
                    drop(timing);
                    note(waited_us(), Some((index, failure.kind)));
                    return Err(FrameUnavailable::Contended { pane_id: entry.id, images: false });
                }
            };
            if timing.is_none() {
                timing = self.counted.as_ref().map(|totals| {
                    let (custody, dispatch) = super::guard_custody::start(totals);
                    (custody.with_spans(collection.take()), dispatch)
                });
            }
            if let Some((custody, _)) = timing.as_mut() {
                custody.note_guard(entry.id);
            }
            guards.push((entry.id, parser, entry.rect));
        }
        let parser_wait_us = waited_us();
        let mut images = Vec::with_capacity(self.entries.len());
        for (index, entry) in self.entries.iter().enumerate() {
            self.image_visits.borrow_mut().push(entry.id);
            let Some(store) = entry.images.try_snapshot() else {
                // When: an image store is contended, the guards are released, then their custody closes.
                drop(images);
                drop(guards);
                drop(timing);
                note(parser_wait_us, Some((index, MissKind::Images)));
                return Err(FrameUnavailable::Contended { pane_id: entry.id, images: true });
            };
            self.image_clones.borrow_mut().push((entry.id, store.len()));
            images.push(store);
        }
        let (custody, dispatch) = timing.unzip();
        note(parser_wait_us, None);
        Ok(HeldVisibleFrame { snapshot, guards, custody, dispatch, images })
    }

    /// Resolve the captured viewport anchors against the held grids and commit the same projections.
    pub(super) fn reconcile_viewports(
        &self,
        panes: &mut crate::app::PaneMap,
        guards: &ParserGuards<'_>,
    ) -> Result<FrameViewports, FrameUnavailable> {
        // Validate every destination before committing any projection; event-loop topology is stable here.
        for entry in &self.entries {
            if !panes.contains_key(&entry.id) {
                // When: `panes` lacks `entry.id`, discard the frame before any viewport write.
                return Err(FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingPane(
                    entry.id,
                )));
            }
        }
        if guards.len() != self.entries.len()
            || guards
                .iter()
                .zip(&self.entries)
                .any(|((id, _, rect), entry)| *id != entry.id || *rect != entry.rect)
        {
            // When: `guards` do not cover the validated `entries`, no partial grid projection is acceptable.
            return Err(FrameUnavailable::StructuralInvalid(LayoutInvalid::VisibleDisagrees));
        }
        for entry in &self.entries {
            let pane = panes
                .get_mut(&entry.id)
                .ok_or(FrameUnavailable::StructuralInvalid(LayoutInvalid::MissingPane(entry.id)))?;
            pane.viewport_anchor = entry.viewport_anchor;
            pane.viewport_top_abs = entry.viewport_top_abs;
        }
        Ok(reconcile_held_viewports(
            panes,
            guards.iter().map(|(id, parser, _)| (*id, &**parser)),
            self.active_id(),
        ))
    }
}

/// Guarded oracle: a weak parser identity prevents address reuse before acknowledgement.
#[cfg(test)]
pub(crate) struct AckTicket {
    pub(crate) receipt: AckReceipt,
    parser: std::sync::Weak<Mutex<Parser>>,
}

/// The guarded test source releases all parser guards before returning the assembly.
#[cfg(test)]
pub(super) struct HeldFrameSource<'guard, 'window> {
    pub(super) guards: ParserGuards<'guard>,
    /// The frame's guard custody; declared after `guards`, so it records right after the last release.
    pub(super) custody: Option<super::guard_custody::GuardCustody>,
    pub(super) images: Vec<super::media::MediaSnapshot>,
    pub(super) viewports: &'window FrameViewports,
    pub(super) active: u64,
    pub(super) broadcast: &'window BTreeSet<u64>,
    pub(super) scrollbar_alpha: &'window HashMap<u64, f32>,
}

#[cfg(test)]
impl FrameSource for HeldFrameSource<'_, '_> {
    fn lend<R>(
        mut self,
        assemble: impl for<'slice, 'grid> FnOnce(&'slice mut [PaneRender<'grid>]) -> R,
    ) -> R {
        let mut panes = pane_renders(
            &mut self.guards,
            &mut self.images,
            self.viewports,
            self.active,
            self.broadcast,
            self.scrollbar_alpha,
        );
        let assembled = assemble(&mut panes);
        // Release in order before the caller presents: the borrows, every guard, then the custody,
        // which records the interval to the last release.
        drop(panes);
        drop(self.guards);
        drop(self.custody);
        assembled
    }
}

/// Build real PaneRender borrows from the held grids, moving each media snapshot exactly once.
#[cfg(test)]
pub(super) fn pane_renders<'a>(
    guards: &'a mut ParserGuards<'_>,
    images: &mut Vec<super::media::MediaSnapshot>,
    viewports: &FrameViewports,
    active: u64,
    broadcast: &BTreeSet<u64>,
    scrollbar_alpha: &HashMap<u64, f32>,
) -> smallvec::SmallVec<[PaneRender<'a>; 8]> {
    // Drain the lists without allocating replacement Arcs. The source keeps the buffer until
    // after the parser guards are released.
    let renders = guards.iter_mut().zip(images.drain(..)).map(|((id, parser, rect), images)| {
        // Read before the grid is lent mutably for the frame.
        let cursor_style =
            sonicterm_render_model::CursorStyle::from_request(parser.cursor_request());
        // The grid and the program's colors are lent together from the one held guard.
        let (grid, colors) = parser.grid_and_color_overrides();
        PaneRender {
            id: *id,
            rect_px: sonicterm_render_model::geometry::PixelRect {
                x: rect.x as i32,
                y: rect.y as i32,
                w: rect.w as u32,
                h: rect.h as u32,
            },
            grid,
            viewport_top_abs: viewports.of(*id),
            is_active: *id == active,
            cursor_style,
            is_broadcast_participant: broadcast.contains(id),
            scrollbar_alpha: scrollbar_alpha.get(id).copied().unwrap_or(0.0),
            inline_media_revision: images.revision,
            inline_images: images.images,
            colors,
        }
    });
    // The zip's exact length keeps common splits inline and sizes a single spill to paired panes.
    let mut panes = smallvec::SmallVec::with_capacity(renders.len());
    panes.extend(renders);
    panes
}

impl App {
    /// Count one immutable collection per valid window layout, even if a view is pending.
    pub(super) fn capture_display_frame(
        &mut self,
        owner: WindowId,
        outer: Rect,
    ) -> Result<Option<DisplayFrame>, FrameUnavailable> {
        #[cfg(test)]
        let _projection = super::invariants::projecting();
        let window = self.registry.windows.get_mut(&owner).ok_or(FrameUnavailable::NoLayout)?;
        let frame = DisplayFrame::capture(window, outer)?;
        // A missing publication is not lock contention and contributes no parser wait sample.
        if let Some(counters) = window.redraw.frame_counters.as_deref_mut() {
            counters.snapshot_collections += 1;
            counters.snapshot_pending += u64::from(frame.is_none());
        }
        Ok(frame)
    }

    /// Present one admitted immutable frame for either window role. A rejected projection
    /// starts no attempt; the native caller receives the original outcome for error handling.
    pub(super) fn present_projected(
        &mut self,
        owner: WindowId,
        frame: &DisplayFrame,
        broadcast: &BTreeSet<u64>,
        scrollbar_alpha: &HashMap<u64, f32>,
        render: impl FnOnce(
            &mut Self,
            super::frame_projection::ProjectedSource<'_>,
        ) -> sonicterm_gpu::core::FrameOutcome,
        post: impl FnMut(u64, u64) -> bool,
    ) -> Result<Option<sonicterm_gpu::core::PresentOutcome>, FrameUnavailable> {
        use super::{frame_projection::ProjectedSource, redraw::FrameSettlement};
        use sonicterm_gpu::core::FrameOutcome;

        #[cfg(test)]
        let _projection = super::invariants::projecting();
        #[cfg(feature = "perf-presented-echo")]
        self.clear_projected_echo(owner);
        let Some(window) = self.registry.windows.get_mut(&owner) else {
            // When: owner has closed, a held frame cannot start a new presentation.
            return Ok(None);
        };
        if !frame.can_project(window) {
            // When: can_project rejects the frame, preserve prior tickets and overlay work.
            window.discard_sync_resets();
            return Ok(None);
        }
        let now = self.dispatch_now();
        let counts_selection = self.counts_selection();
        let window = self.registry.windows.get_mut(&owner).ok_or(FrameUnavailable::NoLayout)?;
        if window.projected_sync_defers(frame, now) {
            // When: projected_sync_defers holds a visible update, issue no tickets or badge work.
            self.defer_synchronized_frame(owner, now);
            return Ok(None);
        }
        let Some(images) = self.collect_draw_media(owner, frame, now)? else {
            // When: collect_draw_media needs a newer publication, do not consume overlay work or tickets.
            return Ok(None);
        };
        let window = self.registry.windows.get_mut(&owner).ok_or(FrameUnavailable::NoLayout)?;
        let active = &frame.entries[frame.active_pos];
        if !frame.apply_draw_overlay(window, counts_selection) {
            // When: apply_draw_overlay rejects stale inputs, preserve any earlier damage tickets.
            window.discard_sync_resets();
            return Ok(None);
        }
        let Some(projected) = frame.project(window) else {
            // When: project rejects the lease, admission's provisional resets prove nothing was drawn.
            window.discard_sync_resets();
            return Ok(None);
        };
        window.coherent_frame_collected();
        let snapshot = self
            .snapshot_projected_redraw_at(owner, frame, now)
            .ok_or(FrameUnavailable::NoLayout)?;
        // Only an admitted frame may update the hover that its renderer is about to read.
        self.refresh_target_hover_from_projection(owner, frame);
        let cursor_visible = {
            // Sample the active publication once, even headless. Newer VT output belongs to a later frame.
            let window = self.registry.windows.get_mut(&owner).ok_or(FrameUnavailable::NoLayout)?;
            let (blink, focused) = window.renderer.as_ref().map_or((false, false), |renderer| {
                (renderer.cursor_blink(), renderer.window_focused())
            });
            let smooth = self.config.terminal.cursor_animation
                == sonicterm_cfg::config::CursorAnimation::Smooth;
            let cursor = super::cursor_blink::sample_published_cursor(
                window, active, now, blink, focused, smooth,
            );
            if let Some(renderer) = window.renderer.as_mut() {
                // Blink phase is separate from the active publication's raw cursor visibility.
                renderer.set_cursor_blink_off(cursor.blink_off);
                renderer.set_cursor_glide_allowed(cursor.glide_allowed);
            }
            // Pair the pane's cached foreground with the admitted OSC facts, not a newer parser title.
            let _ = super::tab_state::refresh_tab_title_from_facts(
                &mut window.tabs,
                frame.tab_index,
                active.id,
                &window.panes[&active.id],
                &active.view.payload.facts,
            );
            cursor.visible
        };
        let attached = self.interaction.palette_attached_window;
        let palette_masks_cursor = if self.registry.main_window_id == Some(owner) {
            self.interaction.command_palette.is_open() && attached.is_none()
        } else {
            // When: owner is a child, its attachment masks the glyph even after the palette closes.
            attached == Some(owner)
        };
        let edit = if self.command_palette_owns_input(owner) {
            if let Some(window) = self.registry.windows.get(&owner) {
                let context = super::overlays::frozen_command_palette_context(window, active);
                let palette = &mut self.interaction.command_palette;
                palette.set_context(context);
                palette.set_tabs(&window.tabs, &self.i18n);
            }
            None
        } else {
            // When: command_palette_owns_input is false, this frame can show the search caret.
            self.projected_search_edit(owner, frame.tab_index)
        };
        let stamp = std::cell::Cell::new(None);
        // Tickets borrow only the frame, leaving the renderer and overlay owners available together.
        let source = ProjectedSource {
            panes: &projected,
            images,
            active: active.id,
            cursor_visible: cursor_visible && !palette_masks_cursor,
            search_return: edit.map(|_| &stamp),
            broadcast,
            scrollbar_alpha,
        };
        #[cfg(feature = "perf-presented-echo")]
        let echo = self.begin_projected_echo(owner, frame);
        let s10_attempt = self.begin_projected_s10(owner, frame, now);
        let recovery = self.begin_projected_recovery(owner, frame);
        let FrameOutcome { outcome, receipts } = render(self, source);
        let returned_at =
            edit.and_then(|_| self.projected_search_return(owner, &outcome, stamp.get()));
        let settlement = FrameSettlement::of(&outcome);
        #[cfg(feature = "perf-presented-echo")]
        let candidate = echo.and_then(|attempt| {
            self.projected_echo_candidate(owner, frame, attempt, settlement, &receipts)
        });
        if let Some(window) = self.registry.windows.get_mut(&owner) {
            // Reset credits belong to the layout as a whole. Receipts revalidate each pane
            // independently so a superseded sibling cannot erase a valid foreground draw.
            let current = frame.is_current(window);
            if !current {
                window.discard_sync_resets();
            }
            let _active_accepted =
                frame.settle_projected(window, projected, settlement, receipts, post);
            if current {
                #[cfg(feature = "perf-presented-echo")]
                if _active_accepted {
                    self.commit_projected_echo(candidate);
                }
                self.finish_projected_recovery(recovery, &outcome);
                self.publish_projected_ime(owner, frame, settlement, edit.zip(returned_at));
                // The strip tracks the last collection, even when a retry earns no row credit.
                let facts =
                    super::status_line::StatusPaneFacts::of_view(&active.view.payload, active.id);
                self.observe_status_pane(owner, facts);
            }
        }
        self.complete_window_redraw(owner, &snapshot, settlement);
        self.finish_projected_s10(owner, frame, settlement, s10_attempt);
        Ok(Some(outcome))
    }

    /// Capture the main owner for guarded comparison tests.
    #[cfg(test)]
    pub(super) fn main_visible_frame_sources(
        &mut self,
        outer: Rect,
    ) -> Result<VisibleFrameSources, FrameUnavailable> {
        let id = self.registry.main_window_id.ok_or(FrameUnavailable::NoLayout)?;
        self.window_visible_frame_sources(id, outer)
    }

    /// Select the child owner for the same guarded comparison.
    #[cfg(test)]
    pub(super) fn child_visible_frame_sources(
        &mut self,
        id: WindowId,
        outer: Rect,
    ) -> Result<VisibleFrameSources, FrameUnavailable> {
        self.window_visible_frame_sources(id, outer)
    }

    #[cfg(test)]
    fn window_visible_frame_sources(
        &mut self,
        id: WindowId,
        outer: Rect,
    ) -> Result<VisibleFrameSources, FrameUnavailable> {
        let window = self.registry.windows.get(&id).ok_or(FrameUnavailable::NoLayout)?;
        let mut sources = VisibleFrameSources::capture(window, outer)?;
        // A counting App times each frame's guard custody; otherwise no handle is cloned.
        sources.counted =
            self.frame_counters.as_ref().map(|counters| Arc::clone(&counters.custody));
        sources.spans = self
            .frame_counters
            .as_ref()
            .and_then(|counters| counters.correlation.as_ref())
            .map(|correlation| std::rc::Rc::clone(&correlation.spans));
        Ok(sources)
    }

    /// Record guarded-oracle misses separately from native snapshot counters.
    #[cfg(test)]
    pub(super) fn note_collection(&mut self, id: WindowId, note: Option<CollectionNote>) {
        let window = self.registry.windows.get_mut(&id);
        if let (Some(counters), Some(note)) =
            (window.and_then(|window| window.redraw.frame_counters.as_deref_mut()), note)
        {
            counters.note_collection(note.parser_wait_us, note.miss);
        }
    }

    /// Only genuine visible contention enters the existing retry-floor adapter.
    ///
    /// Structural invalidity consumes the captured causes and parks every owner frame deadline.
    /// Only a complete projection clears the warning latch.
    pub(super) fn visible_frame_unavailable(
        &mut self,
        id: WindowId,
        why: FrameUnavailable,
        was_dirty: bool,
        now: Instant,
    ) {
        if let Some(window) = self.registry.windows.get_mut(&id) {
            window.discard_sync_resets();
        }
        match why {
            FrameUnavailable::Contended { .. } => {
                // The collection already counted the miss for this owner.
                self.defer_window_lock_contention(id, was_dirty, now)
            }
            FrameUnavailable::NoLayout => {
                if let Some(window) = self.registry.windows.get_mut(&id) {
                    let snapshot = window
                        .redraw
                        .attempt_causes
                        .take()
                        .unwrap_or_else(|| window.redraw.snapshot());
                    window.redraw.settle(snapshot, super::redraw::FrameSettlement::Settled, now);
                }
                // Closing tabs have no frame, no diagnostic, and no pending collection retry.
                if self.registry.main_window_id == Some(id) {
                    self.pending_redraw = false;
                }
                self.pending_redraw_windows.remove(&id);
            }
            FrameUnavailable::StructuralInvalid(reason) => {
                if let Some(window) = self.registry.windows.get_mut(&id) {
                    let snapshot = window
                        .redraw
                        .attempt_causes
                        .take()
                        .unwrap_or_else(|| window.redraw.snapshot());
                    window.redraw.park(snapshot);
                    if !std::mem::replace(&mut window.visible_frame_invalid, true) {
                        tracing::warn!(target: "frame_collection", ?id, ?reason, "invalid visible frame topology; assembly skipped");
                    }
                }
                if self.registry.main_window_id == Some(id) {
                    self.pending_redraw = false;
                }
                self.pending_redraw_windows.remove(&id);
                #[cfg(all(debug_assertions, not(test)))]
                debug_assert!(false, "invalid visible frame topology: {reason:?}");
            }
        }
    }
}

#[cfg(test)]
#[path = "visible_frame_tests.rs"]
mod visible_frame_tests;

#[cfg(test)]
#[path = "visible_frame_attempts_tests.rs"]
mod visible_frame_attempts_tests;

#[cfg(test)]
#[path = "visible_frame_entries_tests.rs"]
mod visible_frame_entries_tests;

#[cfg(test)]
#[path = "visible_frame_projection_tests.rs"]
mod visible_frame_projection_tests;

#[cfg(test)]
#[path = "visible_frame_note_tests.rs"]
mod visible_frame_note_tests;

#[cfg(test)]
#[path = "visible_frame_acquire.rs"]
mod acquire;
#[cfg(test)]
use acquire::acquire_parser;
#[cfg(test)]
#[path = "visible_frame_receipts.rs"]
mod receipts;

#[path = "visible_frame_layout.rs"]
mod layout;
use layout::validate_layout;
pub(super) use layout::EntryHome;
