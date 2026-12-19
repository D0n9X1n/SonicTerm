//! Terminal metadata paired with a single frozen viewport, independent of the parser lock.

use super::{HyperlinkId, MouseTracking, Osc7Cwd, Parser, SyncState};
use sonicterm_grid::{grid::GridView, hyperlink::Hyperlink};
use sonicterm_types::{retained_hash_table_bytes, ColorOverrides, CursorRequest, ResourceAmount};
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

pub(super) type FrozenLinks = HashMap<HyperlinkId, Hyperlink>;

/// Share identical display text with the frozen OSC 7 path without inferring either
/// a missing label or permission to use a display-only path for local operations.
enum DisplayCwd {
    Absent,
    Distinct(String),
    FrozenPath,
}

/// Immutable display state for one pane. Only OSC 8 targets used by displayed cells are retained.
pub struct TerminalFacts {
    colors: Option<Box<ColorOverrides>>,
    cursor_request: Option<CursorRequest>,
    cursor_visible: bool,
    title: Option<Box<str>>,
    icon_title: Option<Box<str>>,
    cwd: DisplayCwd,
    osc7_cwd: Option<Osc7Cwd>,
    cwd_revision: u64,
    mouse_tracking: MouseTracking,
    bracketed_paste: bool,
    sync: SyncState,
    links: Option<Arc<FrozenLinks>>,
    // Drop last, after the owned buffers. Readers share the facts, not separate charges.
    _charge: Option<FactsCharge>,
}

struct FactsCharge {
    total: Arc<AtomicUsize>,
    bytes: usize,
}

// Lifecycle: dropping FactsCharge subtracts its bytes from total even after the parser is gone.
impl Drop for FactsCharge {
    // Ordering: Relaxed updates only the total byte gauge, never publication visibility.
    fn drop(&mut self) {
        self.total.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

// The parser alone edits this index. Weak tables release their strings with the last reader;
// weak string pointers would instead pin the entire string allocation until the next sample.
fn trim_index(index: &mut Vec<Weak<FrozenLinks>>) {
    if index.is_empty() {
        index.shrink_to_fit();
    } else if index.capacity() > 8 && index.len() <= index.capacity() / 4 {
        // When: index capacity far exceeds demand, keep a small floor for overlapping publications.
        index.shrink_to(8);
    }
}

impl Parser {
    // Sample only tables whose readers still exist. A successful upgrade pins both the
    // strings and the buckets during this visit; the weak entry itself holds the Arc header.
    fn frozen_link_bytes(&self) -> usize {
        let mut index = self.frozen_links.borrow_mut();
        if index.is_empty() {
            // When: index is empty, link-free samples need no identity scratch.
            return 0;
        }
        // Share identities across all tables, including URI probes that find a surviving client.
        // No new table can enter this sample and reuse a released allocation's address.
        let mut inline = [0usize; 64];
        let mut used = 0;
        let mut spill: Option<HashSet<usize>> = None;
        let mut first = |text: &Arc<str>| {
            let address = text.as_ptr().addr();
            if let Some(seen) = &mut spill {
                seen.insert(address)
            } else if inline[..used].contains(&address) {
                // When: address is already inline, another client or payload shares that allocation.
                false
            } else if used < inline.len() {
                // When: inline has space, small displaced sets need no heap scratch.
                inline[used] = address;
                used += 1;
                true
            } else {
                // When: inline is full, seed spill with every address so duplicates still count once.
                let mut seen = HashSet::with_capacity(used + 1);
                seen.extend(inline);
                seen.insert(address);
                spill = Some(seen);
                true
            }
        };
        let mut bytes = 0usize;
        let registry = self.hyperlinks();
        index.retain(|weak| {
            let Some(links) = weak.upgrade() else {
                // When: weak cannot upgrade, remove it now to release the expired table header.
                return false;
            };
            for (&id, link) in links.iter() {
                bytes = bytes.saturating_add(registry.displaced_string_bytes(id, link, &mut first));
            }
            true
        });
        trim_index(&mut index);
        let header = size_of::<FrozenLinks>() + 2 * size_of::<usize>();
        bytes
            .saturating_add(index.len() * header)
            .saturating_add(index.capacity() * size_of::<Weak<FrozenLinks>>())
    }

    /// Heap owned by outstanding display facts and their lazy counter, not live program records.
    /// Includes the weak table index and OSC 8 strings no longer owned by the registry.
    // Ordering: Relaxed samples the total in facts_bytes; weak upgrades independently pin link tables.
    #[must_use]
    pub fn display_facts_amount(&self) -> ResourceAmount {
        self.facts_bytes.get().map_or_else(ResourceAmount::default, |total| ResourceAmount {
            bytes: total
                .load(Ordering::Relaxed)
                .saturating_add(size_of::<AtomicUsize>() + 2 * size_of::<usize>())
                .saturating_add(self.frozen_link_bytes()),
            items: 0,
        })
    }

    /// Capture the parser facts for `view` immediately after freezing it under the same guard.
    /// No parser work may intervene: metadata-only sequences need not change the grid's revision.
    ///
    /// # Panics
    /// Panics if `view` cannot be identified as a current view of this parser's grid.
    // Ordering: Relaxed adds bytes to total; the frame source publishes the facts independently.
    #[must_use]
    pub fn display_facts(&self, view: &GridView) -> TerminalFacts {
        // A registry ID is local to its parser. Never resolve an old or foreign cell against it.
        assert!(view.matches_grid(self.grid()), "display view does not match the parser grid");
        let mut links = HashMap::new();
        let registry = self.hyperlinks();
        if !registry.is_empty() {
            // Only displayed cells need targets. Avoid scanning unrelated history or the saved screen.
            for slot in 0..view.rows() {
                let row =
                    view.row_at_abs(view.view_top_abs() + u64::from(slot)).expect("displayed row");
                for id in row.iter().filter_map(|cell| cell.hyperlink()) {
                    if let Entry::Vacant(entry) = links.entry(id) {
                        // Resolve each live target once, even when many cells share its ID.
                        if let Some(link) = registry.lookup(id) {
                            // The view must retain both strings after the registry reclaims the entry.
                            entry.insert(link.clone());
                        }
                    }
                }
            }
        }
        let links = (!links.is_empty()).then(|| Arc::new(links));
        {
            // Prune even on an empty capture: a quiet registry need not be sampled again.
            let mut index = self.frozen_links.borrow_mut();
            index.retain(|weak| weak.strong_count() != 0);
            if let Some(table) = &links {
                index.push(Arc::downgrade(table));
            }
            trim_index(&mut index);
        }
        let osc7_cwd = self.osc7_cwd().cloned();
        let cwd = match (self.cwd(), &osc7_cwd) {
            (None, _) => DisplayCwd::Absent,
            (Some(text), Some(snapshot)) if text == snapshot.path.as_str() => {
                DisplayCwd::FrozenPath
            }
            (Some(text), _) => DisplayCwd::Distinct(text.to_owned()),
        };
        let mut facts = TerminalFacts {
            colors: self.color_overrides().cloned().map(Box::new),
            cursor_request: self.cursor_request(),
            cursor_visible: self.performer.cursor_visible,
            title: self.title().map(Box::from),
            icon_title: self.icon_title().map(Box::from),
            cwd,
            osc7_cwd,
            cwd_revision: self.cwd_revision(),
            mouse_tracking: self.mouse_tracking(),
            bracketed_paste: self.bracketed_paste_enabled(),
            sync: self.synchronized_output(),
            links,
            _charge: None,
        };
        let bytes = facts.owned_bytes();
        if bytes != 0 {
            let total = self.facts_bytes.get_or_init(Arc::default);
            total.fetch_add(bytes, Ordering::Relaxed);
            facts._charge = Some(FactsCharge { total: Arc::clone(total), bytes });
        }
        facts
    }
}

impl TerminalFacts {
    // The last reader frees the buckets. The index accounts for the separately allocated
    // Arc header and any strings that outlive the registry's ownership at sample time.
    fn owned_bytes(&self) -> usize {
        let display = match &self.cwd {
            DisplayCwd::Distinct(text) => text.capacity(),
            DisplayCwd::Absent | DisplayCwd::FrozenPath => 0,
        };
        display
            + self.osc7_cwd().map_or(0, |cwd| cwd.path.capacity() + cwd.authority.capacity())
            + self.title().map_or(0, str::len)
            + self.icon_title().map_or(0, str::len)
            + self.color_overrides().map_or(0, std::mem::size_of_val)
            + self.links.as_ref().map_or(0, |links| {
                retained_hash_table_bytes::<HyperlinkId, Hyperlink>(links.capacity())
            })
    }

    /// Program colors layered over the pane's theme, if any.
    pub fn color_overrides(&self) -> Option<&ColorOverrides> {
        self.colors.as_deref()
    }

    /// Cursor shape and steadiness requested by the program.
    pub fn cursor_request(&self) -> Option<CursorRequest> {
        self.cursor_request
    }

    /// Program cursor visibility, before viewport and UI suppression.
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }

    /// Window title supplied by the program.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Icon title supplied by the program for the tab label.
    pub fn icon_title(&self) -> Option<&str> {
        self.icon_title.as_deref()
    }

    /// Display-only directory for tab labels, not authority for opening a local path.
    pub fn cwd(&self) -> Option<&str> {
        match &self.cwd {
            DisplayCwd::Absent => None,
            DisplayCwd::Distinct(text) => Some(text),
            DisplayCwd::FrozenPath => self.osc7_cwd().map(|snapshot| snapshot.path.as_str()),
        }
    }

    /// Working directory with the host and path provenance needed for local path checks.
    pub fn osc7_cwd(&self) -> Option<&Osc7Cwd> {
        self.osc7_cwd.as_ref()
    }

    /// Identity of the latest directory report, including revocation.
    pub fn cwd_revision(&self) -> u64 {
        self.cwd_revision
    }

    /// Mouse capture requested by the program.
    pub fn mouse_tracking(&self) -> MouseTracking {
        self.mouse_tracking
    }

    /// Whether the pane has enabled bracketed paste.
    pub fn bracketed_paste_enabled(&self) -> bool {
        self.bracketed_paste
    }

    /// Synchronized output mode, epoch and reset count at admission.
    pub fn synchronized_output(&self) -> SyncState {
        self.sync
    }

    /// Metadata of an OSC 8 link from this viewport, never an offscreen or merely open link.
    pub fn hyperlink(&self, id: HyperlinkId) -> Option<&Hyperlink> {
        self.links.as_ref()?.get(&id)
    }
}

#[cfg(test)]
#[path = "vt_display_tests.rs"]
mod vt_display_tests;
