//! A tab's pane tree with a layout revision. Every change to the tree goes through a method here
//! that draws a fresh revision from one process-wide sequence, so a layout computed for one
//! revision is never reused for a different tree, a changed tree, or a clone changed apart.
//!
//! Frame collection reuses the last validated layout while the revision, the outer rectangle and
//! the active pane are unchanged. The pane map's revision proves every cached leaf is still live;
//! a membership change requires another leaf check, not a new layout if the check succeeds.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use sonicterm_cfg::keymap::Direction;
use sonicterm_ui::pane::{PaneId, PaneTree, Rect, SplitterId};

/// The next layout revision; only grows, so no two trees or changes share one.
static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);

/// A fresh revision no earlier tree or change had.
// Ordering: NEXT_REVISION Relaxed; the counter only has to hand out distinct values.
fn next_revision() -> u64 {
    NEXT_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// Reusable verification buffers; only debug builds retain these between layout hits.
#[derive(Debug, Default)]
pub(super) struct LayoutBuffers {
    pub(super) leaves: Vec<PaneId>,
    pub(super) rects: Vec<(PaneId, Rect)>,
}

/// A validated visible layout and what it was computed for.
#[derive(Debug, Clone)]
pub(crate) struct CachedLayout {
    /// The tree revision it was computed from.
    revision: u64,
    /// The outer rectangle it laid out.
    outer: Rect,
    /// The active pane it was validated for.
    active: PaneId,
    /// The map revision that validated every leaf, including zoom-hidden panes.
    membership: Option<NonZeroU64>,
    /// Every leaf, hidden ones included, so a removed hidden pane still invalidates it.
    pub(crate) leaves: Vec<PaneId>,
    /// The visible panes' rectangles, in tree order.
    pub(crate) rects: Vec<(PaneId, Rect)>,
    /// The active pane's position in `rects`.
    pub(crate) active_pos: usize,
}

/// A tab's pane tree, readable as a [`PaneTree`]; changed only through the methods here. It
/// dereferences to `&PaneTree` and never to `&mut PaneTree`, so the compiler refuses any change
/// that would skip the revision; replacing the whole tree goes through `From`, which draws one.
#[derive(Debug)]
pub struct TabTree {
    /// The tree.
    tree: PaneTree,
    /// The revision of the tree's current shape.
    revision: u64,
    /// The last validated layout; only the event loop reads or fills it.
    cache: RefCell<Option<CachedLayout>>,
    #[cfg(debug_assertions)]
    verification: RefCell<LayoutBuffers>,
    /// The last plain layout and the revision and outer rectangle it was computed for, which the
    /// pointer, splitter and resize paths read instead of walking the tree on every event.
    rects: RefCell<Option<(u64, Rect, Vec<(PaneId, Rect)>)>>,
}

impl Clone for TabTree {
    /// A clone keeps the revision: the trees are equal until either changes, which draws a fresh
    /// one. Its cache starts empty.
    fn clone(&self) -> Self {
        Self {
            tree: self.tree.clone(),
            revision: self.revision,
            cache: RefCell::new(None),
            #[cfg(debug_assertions)]
            verification: RefCell::default(),
            rects: RefCell::new(None),
        }
    }
}

impl std::ops::Deref for TabTree {
    type Target = PaneTree;

    /// Every read of the tree: leaves, layout, zoom, containment.
    fn deref(&self) -> &PaneTree {
        &self.tree
    }
}

impl From<PaneTree> for TabTree {
    /// A tree with a fresh revision.
    fn from(tree: PaneTree) -> Self {
        Self {
            tree,
            revision: next_revision(),
            cache: RefCell::new(None),
            #[cfg(debug_assertions)]
            verification: RefCell::default(),
            rects: RefCell::new(None),
        }
    }
}

impl TabTree {
    /// Distinguish a live layout from a split and close that restored the same leaf IDs.
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    /// Run `change` on the tree; a change that reports success draws a fresh revision.
    fn change(&mut self, change: impl FnOnce(&mut PaneTree) -> bool) -> bool {
        let changed = change(&mut self.tree);
        if changed {
            // Every layout computed for the old shape is stale now.
            self.revision = next_revision();
        }
        changed
    }

    /// [`PaneTree::split`].
    pub fn split(&mut self, focus: PaneId, dir: Direction, new_id: PaneId) -> bool {
        self.change(|tree| tree.split(focus, dir, new_id))
    }

    /// [`PaneTree::close`].
    pub fn close(&mut self, id: PaneId) -> bool {
        self.change(|tree| tree.close(id))
    }

    /// [`PaneTree::toggle_zoom`].
    pub fn toggle_zoom(&mut self, active_pane: PaneId) -> bool {
        self.change(|tree| tree.toggle_zoom(active_pane))
    }

    /// [`PaneTree::resize_split`].
    pub fn resize_split(&mut self, active_pane: PaneId, dir: Direction, delta: f32) -> bool {
        self.change(|tree| tree.resize_split(active_pane, dir, delta))
    }

    /// [`PaneTree::resize_splitter_by_delta`].
    pub fn resize_splitter_by_delta(
        &mut self,
        id: &SplitterId,
        outer: Rect,
        delta_x: f32,
        delta_y: f32,
    ) -> bool {
        self.change(|tree| tree.resize_splitter_by_delta(id, outer, delta_x, delta_y))
    }

    /// A copy of [`Self::visit_layout`]'s layout, for tests that keep it.
    #[cfg(test)]
    pub(crate) fn layout_for<E>(
        &self,
        outer: Rect,
        active: PaneId,
        exists: impl Fn(PaneId) -> bool,
        compute: impl FnOnce(&PaneTree) -> Result<CachedLayout, E>,
    ) -> Result<CachedLayout, E> {
        self.visit_layout(outer, active, exists, compute, CachedLayout::clone)
    }

    /// An arbitrary predicate has no lasting membership proof. Check every leaf on each hit.
    #[cfg(test)]
    pub(crate) fn visit_layout<E, Value>(
        &self,
        outer: Rect,
        active: PaneId,
        exists: impl Fn(PaneId) -> bool,
        compute: impl FnOnce(&PaneTree) -> Result<CachedLayout, E>,
        visit: impl FnOnce(&CachedLayout) -> Value,
    ) -> Result<Value, E> {
        self.visit_validated_layout(outer, active, None, exists, |tree, _| compute(tree), visit)
    }

    /// Lend a validated layout. Only a proof from the same pane map and revision skips the
    /// leaf check. A failed check falls through to full validation for the structural error.
    pub(super) fn visit_validated_layout<E, Value>(
        &self,
        outer: Rect,
        active: PaneId,
        membership: Option<NonZeroU64>,
        exists: impl Fn(PaneId) -> bool,
        compute: impl FnOnce(&PaneTree, LayoutBuffers) -> Result<CachedLayout, E>,
        visit: impl FnOnce(&CachedLayout) -> Value,
    ) -> Result<Value, E> {
        let current = self.cache.borrow_mut().as_mut().is_some_and(|cached| {
            if cached.revision != self.revision || cached.outer != outer || cached.active != active
            {
                // When: the revision, outer area or active pane differs, membership cannot validate geometry.
                return false;
            }
            if membership.is_some() && cached.membership == membership {
                // When: membership still certifies every leaf, only visible handle lookups remain.
                return true;
            }
            if !cached.leaves.iter().all(|id| exists(*id)) {
                // When: a cached leaf no longer exists, never stamp the failed check as valid.
                return false;
            }
            cached.membership = membership;
            true
        });
        if current {
            // A current cache matches the tree, geometry and live panes exactly.
            #[cfg(test)]
            HITS.with(|hits| hits.set(hits.get() + 1));
            // A debug build recomputes every hit and requires the same layout, so a change that
            // skipped the revision fails at once instead of drawing a stale frame.
            #[cfg(debug_assertions)]
            if let Ok(mut fresh) = compute(&self.tree, self.verification.take()) {
                let cache = self.cache.borrow();
                let cached = cache.as_ref().expect("a current layout is cached");
                debug_assert_eq!(
                    (&cached.rects, cached.active_pos),
                    (&fresh.rects, fresh.active_pos),
                    "a cached layout differs from a fresh one"
                );
                // No pane handles survive a check, and a large split cannot pin a second layout.
                let limit = super::redraw::RETAINED_PANES;
                if fresh.leaves.capacity() <= limit && fresh.rects.capacity() <= limit {
                    fresh.leaves.clear();
                    fresh.rects.clear();
                    self.verification
                        .replace(LayoutBuffers { leaves: fresh.leaves, rects: fresh.rects });
                }
            }
        } else {
            // When: nothing current is cached, the layout is computed and stored for later frames.
            let fresh = compute(&self.tree, LayoutBuffers::default())?;
            *self.cache.borrow_mut() =
                Some(CachedLayout { revision: self.revision, outer, active, membership, ..fresh });
        }
        let cache = self.cache.borrow();
        // The cache was filled or found current above, and nothing between changes it.
        let cached = cache.as_ref().expect("the layout was cached above");
        Ok(visit(cached))
    }

    /// Lend `visit` every visible pane's rectangle in `outer`, as [`PaneTree::layout`] gives them,
    /// computed once per revision and outer rectangle; a repeat lends the stored list.
    pub(crate) fn with_layout<Value>(
        &self,
        outer: Rect,
        visit: impl FnOnce(&[(PaneId, Rect)]) -> Value,
    ) -> Value {
        let current = self.rects.borrow().as_ref().is_some_and(|(revision, cached_outer, _)| {
            *revision == self.revision && *cached_outer == outer
        });
        if current {
            // A current list matches the tree's revision and the outer rectangle.
            #[cfg(test)]
            RECT_HITS.with(|hits| hits.set(hits.get() + 1));
        } else {
            // When: nothing current is stored, the tree is walked once for this shape.
            *self.rects.borrow_mut() = Some((self.revision, outer, self.tree.layout(outer)));
        }
        let rects = self.rects.borrow();
        // The list was filled or found current above, and nothing between changes it.
        let (_, _, rects) = rects.as_ref().expect("the rects were stored above");
        visit(rects)
    }

    /// [`Self::with_layout`]'s rectangles as an owned list, for a caller that keeps them.
    pub(crate) fn layout(&self, outer: Rect) -> Vec<(PaneId, Rect)> {
        self.with_layout(outer, <[(PaneId, Rect)]>::to_vec)
    }

    /// The tree itself, for code that hands it on as a [`PaneTree`].
    pub(crate) fn tree(&self) -> &PaneTree {
        &self.tree
    }
}

impl CachedLayout {
    /// A layout to store, computed from `leaves`, `rects` and the active position.
    pub(crate) fn new(leaves: Vec<PaneId>, rects: Vec<(PaneId, Rect)>, active_pos: usize) -> Self {
        Self {
            revision: 0,
            outer: Rect::new(0.0, 0.0, 0.0, 0.0),
            active: 0,
            membership: None,
            leaves,
            rects,
            active_pos,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Cache hits on this thread, so a test can tell a hit from a recomputation.
    pub(crate) static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Plain-layout hits on this thread, the same for [`TabTree::with_layout`].
    pub(crate) static RECT_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[path = "tab_tree_tests.rs"]
mod tab_tree_tests;
