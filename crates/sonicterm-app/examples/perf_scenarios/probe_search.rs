//! Search history stimuli and the first verified presentation on either compared ref.

use super::*;
use crate::record::{line_row_on_screen, SearchReceipt};
use crate::scenarios::SearchCase;
use sonicterm_ui::search::{SearchState, SearchWork};

/// The two-stage case waits for the role's final marker before dispatching its edit. The deadline
/// covers both stages; a missing marker or a missing correct frame is never a latency sample.
pub(super) struct SearchTrial {
    case: SearchCase,
    before: SearchWork,
    dense: Option<DenseStart>,
    stimulus: Option<Instant>,
    /// A native redraw the app did not consume while its output revision had to stay pending.
    redraw_withheld: bool,
    pub(super) deadline: Instant,
    pub(super) presented: Option<Instant>,
    pub(super) receipt: Option<SearchReceipt>,
}

/// The role prints the same two marker lines for either seed.
fn search_target(case: SearchCase) -> (&'static str, usize) {
    use SearchCase::{Edit, Prime, Reprime, Revision, RevisionEdit};
    match case {
        Prime => ("~s", 0),
        Edit => ("~s1", 0),
        Revision => ("~s1", 1),
        Reprime => ("~s", 1),
        RevisionEdit => ("~s1", 2),
    }
}

/// Native sizing can change the requested dimensions. The pair compares startup grids;
/// each receipt must still describe the same live primary viewport.
fn dense_grid_matches(grid: &Grid, startup: Option<(u16, u16)>, viewport: Option<u64>) -> bool {
    startup == Some((grid.cols, grid.rows))
        && !grid.is_alt()
        && grid.scrollback_len() == 1_024
        && viewport.is_none()
}

/// A dense marker's newline can arrive separately and evict one more row. Compare the
/// marker and cursor in retained coordinates while the same parser guard covers both.
pub(super) fn marker_line_complete(grid: &Grid, lifetime_row: u64) -> bool {
    lifetime_row
        .checked_sub(grid.scrollback_evicted())
        .is_some_and(|row| row < grid.cursor_absolute_row())
}

/// An unfinished marker invalidates the whole observation. Treating it as missing could
/// hide an unexpected pulse from the exact match check.
fn search_pulses(grid: &Grid, dense: bool) -> Option<[Option<u64>; 2]> {
    let rows = workload::SEARCH_PULSES.map(|marker| line_row_on_screen(grid, marker));
    if dense && rows.iter().flatten().any(|row| !marker_line_complete(grid, *row)) {
        // When: dense rows can still shift, a presentation cannot certify the final focus.
        return None;
    }
    Some(rows.map(|row| row.and_then(|row| row.checked_sub(grid.scrollback_evicted()))))
}

/// Capture the reference point before a stimulus, never after an output acknowledgement.
struct DenseStart {
    evicted: u64,
    focus: Option<u32>,
}

impl DenseStart {
    /// The seed fills history and the top of the live screen. Every retained seed row
    /// starts with one match; only the two burst markers can match below the sentinel.
    fn verify(
        &self,
        case: SearchCase,
        search: &SearchState,
        sentinel: u64,
        evicted: u64,
        pulses: [Option<u64>; 2],
    ) -> Option<(u64, u64)> {
        let (needle, count) = search_target(case);
        let removed = evicted.checked_sub(self.evicted)?;
        let seeds = sentinel.checked_sub(evicted)?;
        let output = matches!(case, SearchCase::Revision | SearchCase::RevisionEdit);
        if output != (removed > 0)
            || search.scrollback_len != 1_024
            || !(1_025..1_024 + u64::from(search.visible_rows)).contains(&seeds)
            || seeds > workload::SEARCH_ROWS as u64
            || search.query != needle
            || search.cursor() != needle.len()
            || search.selected_range().is_some()
            || pulses[..count].iter().any(Option::is_none)
            || pulses[count..].iter().any(Option::is_some)
        {
            return None;
        }
        let expected = (0..seeds).map(Some).chain(pulses.into_iter().take(count));
        let exact = expected.eq(search.matches.iter().map(|hit| {
            (hit.col_start == 0 && usize::from(hit.col_end) == needle.len())
                .then_some(u64::from(hit.row))
        }));
        let focus = if case == SearchCase::Revision {
            u64::from(self.focus?).checked_sub(removed)?
        } else {
            u64::from(search.scrollback_len)
        };
        (exact && search.current == Some(usize::try_from(focus).ok()?)).then_some((removed, seeds))
    }
}

/// The sparse seed has just three possible matches before the first output trigger.
fn correct_matches(
    case: SearchCase,
    search: &SearchState,
    seed: u64,
    pulses: [Option<u64>; 2],
) -> bool {
    let (needle, pulse_count) = search_target(case);
    if search.query != needle
        || search.cursor() != needle.len()
        || search.selected_range().is_some()
    {
        return false;
    }
    let middle = seed + workload::SEARCH_ROWS as u64 / 2;
    let tail = seed + workload::SEARCH_ROWS as u64 - 1;
    let seeded = [seed, middle, tail];
    let seed_start = usize::from(needle == "~s1");
    let expected =
        seeded[seed_start..].iter().copied().map(Some).chain(pulses.into_iter().take(pulse_count));
    let exact = expected.eq(search.matches.iter().map(|hit| {
        (hit.col_start == 0 && usize::from(hit.col_end) == needle.len())
            .then_some(u64::from(hit.row))
    }));
    // Missing pulses must not compare equal to a malformed hit. Edits anchor to the first match
    // in the live viewport; a revision alone preserves the previously selected seed tail.
    let selected = if case == SearchCase::Revision {
        search.matches.iter().position(|hit| u64::from(hit.row) == tail)
    } else {
        let first = search.matches.partition_point(|hit| hit.row < search.scrollback_len);
        Some(first.min(search.matches.len().saturating_sub(1)))
    };
    exact && pulses[..pulse_count].iter().all(Option::is_some) && search.current == selected
}

impl Probe {
    fn main_search(&self) -> Option<&SearchState> {
        let window = self.app.main()?;
        window.tab_states.get(window.tabs.active_index())?.search.as_ref()
    }

    /// Arm before the input; neither the later oracle inspection nor file transport contributes
    /// to the timestamp at which the renderer actually returned from presenting the frame.
    pub(super) fn begin_search_trial(&mut self, event_loop: &ActiveEventLoop, case: SearchCase) {
        let Some(search) = self.main_search() else {
            self.invalidate(event_loop, "search fixture lost its active field".into());
            return;
        };
        let before = search.work();
        let dense = if self.plan.variant == "dense-stream" {
            let Some(evicted) = self.role_grid(0, Grid::scrollback_evicted) else {
                self.invalidate(
                    event_loop,
                    "dense search needs the starting history identity".into(),
                );
                return;
            };
            Some(DenseStart { evicted, focus: search.current_match().map(|hit| hit.row) })
        } else {
            None
        };
        if case == SearchCase::Prime {
            self.scrollback_rows_retained = self.retained_history(0);
        }
        let start = Instant::now();
        self.search_trial = Some(SearchTrial {
            case,
            before,
            dense,
            stimulus: None,
            redraw_withheld: false,
            deadline: start + Duration::from_secs(5),
            presented: None,
            receipt: None,
        });
        match case {
            SearchCase::Prime | SearchCase::Reprime => self.search_commit(event_loop, "~s"),
            SearchCase::Edit => self.search_commit(event_loop, "1"),
            SearchCase::Revision | SearchCase::RevisionEdit => {
                // The PTY's blank input line releases exactly one five-line burst on each host.
                if case == SearchCase::Revision {
                    self.search_trial.as_mut().unwrap().stimulus = Some(Instant::now());
                }
                if !self
                    .role_pane(0)
                    .and_then(|pane| pane.pty.as_ref())
                    .is_some_and(|pty| pty.send_input_nonblocking(vec![b'\r']).is_ok())
                {
                    self.invalidate(
                        event_loop,
                        "search role did not accept its burst trigger".into(),
                    );
                }
            }
        }
    }

    /// Deliver the same production IME commit as the historical search workload on both refs.
    fn search_commit(&mut self, event_loop: &ActiveEventLoop, text: &str) {
        let event = WindowEvent::Ime(Ime::Commit(text.to_owned()));
        self.search_trial.as_mut().unwrap().stimulus = Some(Instant::now());
        self.window_input(event_loop, event);
    }

    /// Keep a revision pending across native redraws until its marker is acknowledged. Remember
    /// that the app still considers a withheld native request in flight, even if several coalesce.
    pub(super) fn defer_search_redraw(&mut self) -> bool {
        let Some(trial) = self.search_trial.as_mut() else { return false };
        let waiting = trial.case == SearchCase::RevisionEdit && trial.stimulus.is_none();
        trial.redraw_withheld |= waiting;
        waiting
    }

    /// Called only after role zero's PaneOutput was acknowledged. A marker missing under the guard
    /// will publish a fresh wake; a busy parser is waited for once, no longer than the phase bound.
    fn ready_search_edit(&self) -> Result<Option<bool>, &'static str> {
        let Some(trial) = &self.search_trial else { return Ok(None) };
        if trial.case != SearchCase::RevisionEdit || trial.stimulus.is_some() {
            return Ok(None);
        }
        let pane = self.role_pane(0).ok_or("revision-edit lost its role pane")?;
        let parser = pane
            .parser
            .try_lock_until(trial.deadline)
            .ok_or("revision-edit could not read the acknowledged marker within its phase bound")?;
        if Instant::now() >= trial.deadline {
            return Err("revision-edit marker missed its phase bound");
        }
        let grid = parser.grid();
        let Some(row) = line_row_on_screen(grid, workload::SEARCH_PULSES[1]) else {
            return Ok(None);
        };
        if trial.dense.is_some() && !marker_line_complete(grid, row) {
            // When: the marker's newline is still pending, its output wake must precede the edit.
            return Ok(None);
        }
        if self.main_search().is_none_or(|search| search.last_revision == grid.revision()) {
            return Err("revision-edit did not encounter pending search work");
        }
        Ok(Some(trial.redraw_withheld))
    }

    /// The acknowledged marker orders the edit. Only a genuinely withheld callback needs a native
    /// replacement; asking for it is not presentation evidence, and no guard spans the edit.
    pub(super) fn wait_for_search_pulse(&mut self, event_loop: &ActiveEventLoop) {
        match self.ready_search_edit() {
            Ok(Some(replace_redraw)) => {
                self.search_commit(event_loop, "1");
                if replace_redraw {
                    if let Some(window) = self.app.main_window() {
                        window.request_redraw();
                    }
                }
            }
            Ok(None) => {}
            Err(reason) => self.invalidate(event_loop, reason.into()),
        }
    }

    /// The caller has witnessed an advance of this main redraw's successful-frame counter. A
    /// presented caret rectangle additionally certifies the current *painted* query and count label.
    pub(super) fn observe_search_present(&mut self, ended: Instant, present_seq: u64) {
        let Some(trial) = &self.search_trial else { return };
        let Some(started) = trial.stimulus else { return };
        if trial.presented.is_some() || ended > trial.deadline {
            return;
        }
        let Some(search) = self.main_search() else { return };
        let Some(sentinel) = self.sentinel_rows.first().copied().flatten() else { return };
        let mut dense_counts = None;
        let correct = self.role_grid(0, |grid| {
            // A viewport-only field cannot certify an edit even when all sparse hits are visible.
            if grid.revision() != search.last_revision || search.count_label() == "…" {
                return false;
            }
            let Some(pulses) = search_pulses(grid, trial.dense.is_some()) else {
                return false;
            };
            let retained = grid.scrollback_len();
            if let Some(dense) = &trial.dense {
                if self.active_pane() != self.role_panes.first().copied()
                    || search.visible_rows != grid.rows
                    || !self.role_pane(0).is_some_and(|pane| {
                        dense_grid_matches(grid, self.grid, pane.viewport_top_abs)
                    })
                {
                    return false;
                }
                dense_counts =
                    dense.verify(trial.case, search, sentinel, grid.scrollback_evicted(), pulses);
                return dense_counts.is_some();
            }
            let Some(seed) =
                sentinel.checked_sub(workload::SEARCH_ROWS as u64 + grid.scrollback_evicted())
            else {
                return false;
            };
            retained >= workload::SEARCH_ROWS.saturating_sub(usize::from(grid.rows))
                && correct_matches(trial.case, search, seed, pulses)
        });
        if correct != Some(true)
            || !self
                .app
                .main_renderer()
                .is_some_and(|renderer| renderer.search_field_caret_rect(search, "").is_some())
        {
            return;
        }
        let work = search.work();
        let receipt = SearchReceipt {
            stimulus_to_present_ms: ms_between(started, ended),
            full_scans: work.full_scans - trial.before.full_scans,
            rows_scanned: work.rows_scanned - trial.before.rows_scanned,
            matches: search.matches.len(),
            retained_rows: search.scrollback_len,
            evicted_rows: dense_counts.map(|(removed, _)| removed),
            seed_matches: dense_counts.map(|(_, seeds)| seeds),
            rebased_matches: dense_counts
                .map(|_| work.rebased_matches.wrapping_sub(trial.before.rebased_matches)),
            present_seq,
        };
        let trial = self.search_trial.as_mut().unwrap();
        trial.receipt = Some(receipt);
        trial.presented = Some(ended);
    }
}

#[cfg(test)]
#[path = "probe_search_tests.rs"]
mod probe_search_tests;
