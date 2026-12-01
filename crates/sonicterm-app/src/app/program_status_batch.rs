//! One batch's OSC 7501 summaries, bounded before they reach the App. Neighbours the App cannot
//! tell apart collapse, and a flood is capped: the first and last summaries and the needs-you
//! entries and exits (rule 2) are what it keeps, and each gap it leaves is counted on the summary
//! after it.

use sonicterm_vt::vt::{StatusState, StatusSummary};

use super::super::UserEvent;
use super::PaneVtHandles;

/// The most `ProgramStatus` events one batch forwards.
pub(in crate::app) const MAX_BATCH_STATUSES: usize = 64;

/// One summary to forward, and how many distinct states the cap dropped just before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct KeptStatus {
    pub(in crate::app) summary: StatusSummary,
    pub(in crate::app) skipped: u32,
}

/// What the App reads from a summary: the marker's state and percentage, and whether a `done` or
/// `error` waits. Two summaries equal on this differ only in generation and change order.
fn app_view(summary: &StatusSummary) -> (Option<(StatusState, Option<u8>)>, bool) {
    (summary.top.map(|top| (top.state, top.progress)), summary.unseen)
}

/// Whether `summary` needs the user: its most urgent record is blocked or error.
fn needs_you(summary: &StatusSummary) -> bool {
    matches!(summary.top.map(|top| top.state), Some(StatusState::Blocked | StatusState::Error))
}

/// Bound `summaries`, one batch's changes in stream order. Each run of neighbours with the same
/// [`app_view`] keeps its last, the newest generation, so the batch's last summary always stays.
/// Past [`MAX_BATCH_STATUSES`], the first and last stay, and the newest needs-you entries and exits
/// fill the cap exactly, the last counted once when it is itself an edge. The kept edges start
/// with a move away from the first state, so every needs-you change between two kept summaries
/// happened in the stream; when the newest fill would open on the first state's side, its oldest
/// edge is dropped and the batch forwards one under the cap.
pub(in crate::app) fn bound_statuses(summaries: Vec<StatusSummary>) -> Vec<KeptStatus> {
    let mut runs: Vec<StatusSummary> = Vec::new();
    for summary in summaries {
        match runs.last_mut() {
            Some(last) if app_view(last) == app_view(&summary) => *last = summary,
            _ => runs.push(summary),
        }
    }
    if runs.len() <= MAX_BATCH_STATUSES {
        // When: the collapsed `runs` fit the cap, every state is forwarded.
        return runs.into_iter().map(|summary| KeptStatus { summary, skipped: 0 }).collect();
    }
    let last = runs.len() - 1;
    let edges: Vec<usize> = (1..=last)
        .filter(|&index| needs_you(&runs[index]) != needs_you(&runs[index - 1]))
        .collect();
    // The first state takes one slot; the last takes another only when it is not itself an edge.
    let last_is_edge = edges.last() == Some(&last);
    let budget = MAX_BATCH_STATUSES - 1 - usize::from(!last_is_edge);
    let mut from = edges.len().saturating_sub(budget);
    if from > 0
        && edges.get(from).is_some_and(|&index| needs_you(&runs[index]) == needs_you(&runs[0]))
    {
        // The newest fill would open on the first state's side, so its oldest edge is dropped and
        // the App never reads a needs-you change the stream did not make.
        from += 1;
    }
    let mut indices = vec![0];
    indices.extend(edges.get(from..).unwrap_or_default());
    indices.push(last);
    indices.dedup();
    let mut previous = None;
    indices
        .into_iter()
        .map(|index| {
            let skipped = previous.map_or(0, |before| index - before - 1);
            previous = Some(index);
            KeptStatus { summary: runs[index], skipped: u32::try_from(skipped).unwrap_or(u32::MAX) }
        })
        .collect()
}

/// Send `summaries` bounded, one event each in order, and count the states the cap dropped in
/// `handles`, logging only when the pane's running total passes a power of two.
pub(in crate::app) fn forward_statuses(
    handles: &PaneVtHandles,
    summaries: Vec<StatusSummary>,
    emit_event: &mut impl FnMut(UserEvent),
) {
    let kept = bound_statuses(summaries);
    let dropped: u64 = kept.iter().map(|kept| u64::from(kept.skipped)).sum();
    if dropped > 0 {
        let before = handles.program_status_drops.get();
        let total = before.saturating_add(dropped);
        handles.program_status_drops.set(total);
        if before == 0 || total.ilog2() > before.ilog2() {
            tracing::debug!(target: "vt", dropped, total, "OSC 7501 flood: states capped");
        }
    }
    for KeptStatus { summary, skipped } in kept {
        emit_event(UserEvent::ProgramStatus { pane_id: handles.pane_id, summary, skipped });
    }
}
