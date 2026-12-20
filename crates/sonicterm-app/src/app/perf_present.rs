//! The S10 attribution watch: per-present records a perf harness arms for one pane. Each presented
//! main-window attempt emits one `sonic::perf_present` WARN line per watched pane in the frame,
//! carrying the update identity, cursor-relative markers and admission of the sampled frame.
//! A failed or retried attempt emits nothing.

use std::collections::HashMap;
use std::time::Instant;

use sonicterm_gpu::frame_stats::FrameStatsSink;
use sonicterm_render_model::GridRead;
#[cfg(test)]
use sonicterm_vt::vt::Parser;
use sonicterm_vt::vt::SyncState;
use winit::window::WindowId;

use super::redraw::FrameSettlement;
use super::sync_frame::SyncAdmission;
use super::visible_frame::DisplayFrame;
use super::WindowState;

/// The longest sentinel or prompt a watch accepts, in bytes.
const MARKER_MAX_BYTES: usize = 128;
/// Rows above the cursor's row a marker scan reaches, on every host: cmd.exe's banner needs 8.
const MARKER_ROWS_ABOVE: u16 = 8;
/// The log target every attribution line uses.
pub(super) const PERF_PRESENT_TARGET: &str = "sonic::perf_present";

impl super::App {
    /// Arm per-present S10 attribution for pane `pane_id`. `nonce` is the sentinel line bound to the
    /// run's nonce, exactly as the workload prints it, and `prompt` the shell's prompt; each is at
    /// most 128 bytes and not empty. `updates` is the phase's logical update count, which bounds the
    /// watch at `4 × updates + 64` lines. Returns the arming id every line carries; re-arming a pane
    /// replaces its watch. `None` when the frame-counter gate is off, the pane does not exist, a
    /// marker is empty or too long, `updates` is 0 or the arming ids are exhausted.
    #[doc(hidden)]
    pub fn arm_s10_attribution(
        &mut self,
        pane_id: u64,
        nonce: &str,
        prompt: &str,
        updates: u32,
    ) -> Option<u64> {
        let usable = |marker: &str| !marker.is_empty() && marker.len() <= MARKER_MAX_BYTES;
        if !usable(nonce) || !usable(prompt) || updates == 0 || self.pane_by_id(pane_id).is_none() {
            // When: `usable` rejects a marker, `updates` is 0 or `find_pane` finds no `pane_id`, nothing is armed.
            return None;
        }
        let counters = self.frame_counters.as_mut()?;
        let arming = counters.next_s10_arming;
        counters.next_s10_arming = arming.checked_add(1)?;
        let watch = S10Watch::new(arming, nonce, prompt, updates);
        counters.s10_watches.insert(pane_id, watch);
        Some(arming)
    }

    /// Disarm pane `pane_id`'s S10 attribution watch. Lines already emitted stay in the log; there is
    /// nothing to drain. Disarming a pane with no watch does nothing.
    #[doc(hidden)]
    pub fn disarm_s10_attribution(&mut self, pane_id: u64) {
        if let Some(counters) = self.frame_counters.as_mut() {
            counters.s10_watches.remove(&pane_id);
        }
    }

    /// Check the counter gate and watches before walking either kind of frame.
    fn s10_context(&self, id: WindowId) -> Option<(&WindowState, &HashMap<u64, S10Watch>)> {
        let watches = &self.frame_counters.as_ref()?.s10_watches;
        if watches.is_empty() {
            // When: watches is empty, ordinary redraws have no attribution work.
            return None;
        }
        Some((self.registry.windows.get(&id)?, watches))
    }

    /// Attribute only the exact displayed publications in draw order, never newer live output.
    pub(super) fn frozen_s10_candidates(
        &self,
        id: WindowId,
        frame: &DisplayFrame,
        now: Instant,
    ) -> Vec<S10Candidate> {
        if self.registry.main_window_id != Some(id) {
            // When: id is not main, its renderer cannot supply the main presentation sequence.
            return Vec::new();
        }
        let Some((window, watches)) = self.s10_context(id) else {
            // When: s10_context is absent, skip even the publication identity walk.
            return Vec::new();
        };
        if !frame.is_current(window) {
            // When: is_current rejects any binding, even a watched sibling cannot represent this frame.
            return Vec::new();
        }
        frame
            .entries
            .iter()
            .filter_map(|entry| {
                let watch = watches.get(&entry.id)?;
                let view = &entry.view.payload;
                watch.candidate(
                    window,
                    entry.id,
                    view.facts.synchronized_output(),
                    GridRead::Frozen(&view.grid),
                    now,
                )
            })
            .collect()
    }

    /// Emit one line per candidate of a presented attempt whose window sequence is `presented_seq`;
    /// an attempt that did not present (`None`) emits nothing and drops its candidates.
    pub(super) fn commit_s10_candidates(
        &mut self,
        candidates: Vec<S10Candidate>,
        presented_seq: Option<u64>,
    ) {
        let (Some(seq), Some(counters)) = (presented_seq, self.frame_counters.as_mut()) else {
            // When: `presented_seq` or `frame_counters` is None, the attempt's candidates are dropped.
            return;
        };
        for candidate in candidates {
            if let Some(line) = counters
                .s10_watches
                .get_mut(&candidate.pane_id)
                .and_then(|watch| watch.admit(&candidate))
            {
                line.emit(seq);
            }
        }
    }
}

#[cfg(test)]
impl crate::app::App {
    /// Compare frozen attribution against the same watches on guarded live grids.
    pub(super) fn s10_candidates<'guard>(
        &self,
        id: WindowId,
        guarded: impl Iterator<Item = (u64, &'guard Parser)>,
        now: Instant,
    ) -> Vec<S10Candidate> {
        let Some((window, watches)) = self.s10_context(id) else {
            // When: s10_context is absent, leave the guarded iterator untouched.
            return Vec::new();
        };
        guarded
            .filter_map(|(pane_id, parser)| {
                let watch = watches.get(&pane_id)?;
                watch.candidate(
                    window,
                    pane_id,
                    parser.synchronized_output(),
                    GridRead::Live(parser.grid()),
                    now,
                )
            })
            .collect()
    }
}

/// One pane's armed watch: its arming, owned markers (at most 128 bytes each) and line budget.
#[derive(Debug)]
pub(crate) struct S10Watch {
    arming: u64,
    sentinel: String,
    prompt: String,
    /// Present lines this arming may emit before its one `overflow` line.
    capacity: u64,
    emitted: u64,
    overflowed: bool,
}

impl S10Watch {
    /// A watch of arming `arming` for a phase of `updates` updates: `4 × updates + 64` lines.
    fn new(arming: u64, sentinel: &str, prompt: &str, updates: u32) -> Self {
        Self {
            arming,
            sentinel: sentinel.to_owned(),
            prompt: prompt.to_owned(),
            capacity: 4 * u64::from(updates) + 64,
            emitted: 0,
            overflowed: false,
        }
    }

    /// Admission and both marker checks describe the same guarded or published pane state.
    fn candidate(
        &self,
        window: &WindowState,
        pane_id: u64,
        state: SyncState,
        grid: GridRead<'_>,
        now: Instant,
    ) -> Option<S10Candidate> {
        let admission = window.sync_admission(pane_id, state, now)?;
        let sentinel = line_near_cursor(grid, &self.sentinel, MARKER_ROWS_ABOVE);
        let prompt = line_near_cursor(grid, &self.prompt, MARKER_ROWS_ABOVE);
        Some(S10Candidate { pane_id, state, sentinel, prompt, admission })
    }

    /// The line `candidate` emits under this watch: a present line within capacity, then one overflow
    /// line, then nothing.
    fn admit(&mut self, candidate: &S10Candidate) -> Option<S10Line> {
        if self.overflowed {
            // When: `overflowed` is set, the overflow line was emitted and the arming emits nothing more.
            return None;
        }
        if self.emitted == self.capacity {
            // When: `emitted` reached `capacity`, one overflow line ends the arming's output.
            self.overflowed = true;
            return Some(S10Line::Overflow {
                arming: self.arming,
                pane_id: candidate.pane_id,
                emitted: self.emitted,
            });
        }
        self.emitted += 1;
        Some(S10Line::Present { arming: self.arming, candidate: *candidate })
    }
}

/// Whether a visible row from the cursor's row up to `rows_above` rows above it starts with `text`;
/// each row compares at most `text`'s character count of columns.
pub(super) fn line_near_cursor<'grid>(
    grid: impl Into<GridRead<'grid>>,
    text: &str,
    rows_above: u16,
) -> bool {
    #[cfg(test)]
    perf_present_tests::projected_tests::SCANS.with(|scans| scans.set(scans.get() + 1));
    let grid = grid.into();
    let cursor_row = grid.cursor().row.min(grid.rows().saturating_sub(1));
    // Cursor rows start at the live screen, not the pinned viewport. A pin can hide the
    // cursor but still show earlier live rows, so skip missing rows individually.
    let live_top = grid.scrollback_len() as u64;
    (cursor_row.saturating_sub(rows_above)..=cursor_row)
        .filter_map(|row| grid.row_at_abs(live_top + u64::from(row)))
        .any(|line| {
            text.chars()
                .enumerate()
                .all(|(column, expected)| line.get(column).is_some_and(|cell| cell.ch == expected))
        })
}

/// One watched pane's record of an admitted attempt, independent of subsequent output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct S10Candidate {
    pane_id: u64,
    state: SyncState,
    sentinel: bool,
    prompt: bool,
    admission: SyncAdmission,
}

/// A line a presented attempt emits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum S10Line {
    /// One watched pane's record of the presented frame.
    Present { arming: u64, candidate: S10Candidate },
    /// The arming's capacity was spent; it emits nothing more.
    Overflow { arming: u64, pane_id: u64, emitted: u64 },
}

impl S10Line {
    /// Write the line at WARN on `sonic::perf_present`, naming the main window's presented sequence `seq`.
    fn emit(self, seq: u64) {
        match self {
            Self::Present { arming, candidate } => tracing::warn!(
                target: PERF_PRESENT_TARGET,
                kind = "present",
                arming,
                seq,
                window = "main",
                pane = candidate.pane_id,
                resets = candidate.state.resets,
                epoch = candidate.state.epoch,
                set = candidate.state.set,
                sentinel = candidate.sentinel,
                prompt = candidate.prompt,
                admission = candidate.admission.name(),
                "perf_present"
            ),
            Self::Overflow { arming, pane_id, emitted } => tracing::warn!(
                target: PERF_PRESENT_TARGET,
                kind = "overflow",
                arming,
                seq,
                window = "main",
                pane = pane_id,
                emitted,
                "perf_present"
            ),
        }
    }
}

// Keep the counting sink alive across render. Sibling renderers can share a device,
// and a replacement renderer can start at the same successful frame count.
struct S10Evidence {
    sink: FrameStatsSink,
    device: u64,
    sequence: u64,
}

pub(super) struct ProjectedS10 {
    before: S10Evidence,
    next_arming: u64,
    candidates: Vec<S10Candidate>,
}

impl WindowState {
    fn projected_s10_evidence(&self, _owner: WindowId) -> Option<S10Evidence> {
        #[cfg(test)]
        if self.renderer.is_none() {
            // When: renderer is absent, only a headless fixture can supply an observation.
            let sample = perf_present_tests::projected_tests::sample(_owner)?;
            return sample.usable.then_some(S10Evidence {
                sink: sample.sink?,
                device: sample.device,
                sequence: sample.sequence,
            });
        }
        let renderer = self.renderer.as_ref()?;
        if !renderer.device_accepts_gpu_work() {
            // When: device_accepts_gpu_work is false, the count cannot prove a successful presentation.
            return None;
        }
        Some(S10Evidence {
            sink: renderer.frame_stats_sink()?.clone(),
            device: renderer.device_generation(),
            sequence: renderer.successful_frame_count(),
        })
    }
}

impl crate::app::App {
    /// Sample watched main panes before rendering changes their admission context.
    pub(super) fn begin_projected_s10(
        &self,
        owner: WindowId,
        frame: &DisplayFrame,
        now: Instant,
    ) -> Option<ProjectedS10> {
        let counters = self.frame_counters.as_ref()?;
        if counters.s10_watches.is_empty() || self.registry.main_window_id != Some(owner) {
            // When: no watches are armed or owner is a child, skip renderer reads and frame scans.
            return None;
        }
        let before = self.registry.windows.get(&owner)?.projected_s10_evidence(owner)?;
        let candidates = self.frozen_s10_candidates(owner, frame, now);
        (!candidates.is_empty()).then_some(ProjectedS10 {
            before,
            next_arming: counters.next_s10_arming,
            candidates,
        })
    }

    /// Attribute only a single successful advance of this attempt's main renderer.
    pub(super) fn finish_projected_s10(
        &mut self,
        owner: WindowId,
        frame: &DisplayFrame,
        settlement: FrameSettlement,
        attempt: Option<ProjectedS10>,
    ) {
        let Some(mut attempt) = attempt else {
            // When: attempt is absent, ordinary frames owe no attribution work.
            return;
        };
        if settlement != FrameSettlement::Presented || self.registry.main_window_id != Some(owner) {
            // When: settlement or owner differs, even renderer progress cannot credit this frame.
            return;
        }
        let Some((window, watches)) = self.s10_context(owner) else {
            // When: s10_context disappeared during rendering, the attempt has no live target.
            return;
        };
        let Some(after) = window.projected_s10_evidence(owner) else {
            // When: projected_s10_evidence is missing, a scheduler outcome alone is not proof.
            return;
        };
        if !attempt.before.sink.same_sink(&after.sink)
            || attempt.before.device != after.device
            || attempt.before.sequence.checked_add(1) != Some(after.sequence)
            || !frame.is_current(window)
        {
            // When: renderer, device, sequence or frame no longer agrees, the sample is ambiguous.
            return;
        }
        // Arming ids never wrap. A replacement watch cannot inherit a sample, even for identical text.
        attempt.candidates.retain(|candidate| {
            watches.get(&candidate.pane_id).is_some_and(|watch| watch.arming < attempt.next_arming)
        });
        self.commit_s10_candidates(attempt.candidates, Some(after.sequence));
    }
}

#[cfg(test)]
#[path = "perf_present_tests.rs"]
mod perf_present_tests;
