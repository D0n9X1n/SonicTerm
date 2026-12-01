//! OSC 7501 program status through the pane worker: each change is its own event, in order,
//! however the PTY split the bytes into batches (rule 2, clarified).

use super::super::spawn_pane_tests::*;
use super::*;

/// The `ProgramStatus` summaries `events` carry, in order.
fn program_statuses(events: &[UserEvent]) -> Vec<sonicterm_vt::vt::StatusSummary> {
    events
        .iter()
        .filter_map(|event| match event {
            UserEvent::ProgramStatus { summary, .. } => Some(*summary),
            _ => None,
        })
        .collect()
}

/// The `skipped` counts the `ProgramStatus` events in `events` carry, in order.
fn skipped_counts(events: &[UserEvent]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|event| match event {
            UserEvent::ProgramStatus { skipped, .. } => Some(*skipped),
            _ => None,
        })
        .collect()
}

/// Whether `summary` needs the user: its top record is blocked or error.
fn needs(summary: &sonicterm_vt::vt::StatusSummary) -> bool {
    use sonicterm_vt::vt::StatusState;
    matches!(summary.top.map(|top| top.state), Some(StatusState::Blocked | StatusState::Error))
}

/// The needs-you entries (`true`) and exits (`false`) of `summaries`, in order, from a pane that
/// needed nothing before them.
fn needs_edges(summaries: &[sonicterm_vt::vt::StatusSummary]) -> Vec<bool> {
    let mut before = false;
    let mut edges = Vec::new();
    for summary in summaries {
        if needs(summary) != before {
            before = needs(summary);
            edges.push(before);
        }
    }
    edges
}

/// What the parser itself published for `bytes`, unbounded: one summary per change.
fn parser_statuses(bytes: &str) -> Vec<sonicterm_vt::vt::StatusSummary> {
    let (pane, _handles) = pane_and_worker_handles();
    let events = pane.parser.lock().advance(bytes.as_bytes());
    events
        .into_iter()
        .filter_map(|event| match event {
            sonicterm_vt::vt::VtEvent::ProgramStatus(summary) => Some(summary),
            _ => None,
        })
        .collect()
}

/// Four reports that change the pane's state: blocked, done, error, done.
const FOUR_TRANSITIONS: &str = "\x1b]7501;state=blocked:kind=permission\x07\
    \x1b]7501;state=done\x07\x1b]7501;state=error\x07\x1b]7501;state=done\x07";

/// One emitted transition: the store's generation, its top state and progress, and whether a
/// `done` or `error` waits. `changed_at` is left out: its clock is shared by every pane.
type Transition = (u64, Option<(sonicterm_vt::vt::StatusState, Option<u8>)>, bool);

/// The transitions a fresh pane's worker emits when `bytes` arrive as the batches `cuts` makes.
fn statuses_over(bytes: &str, cuts: &[usize]) -> Vec<Transition> {
    let (_pane, handles) = pane_and_worker_handles();
    let mut sent = Vec::new();
    let mut start = 0;
    for &end in cuts.iter().chain(std::iter::once(&bytes.len())) {
        sent.extend(program_statuses(&program_batch(&handles, &bytes[start..end])));
        start = end;
    }
    sent.iter()
        .map(|summary| {
            let top = summary.top.map(|top| (top.state, top.progress));
            (summary.generation, top, summary.unseen)
        })
        .collect()
}

/// A batch is a transport detail (rule 2): `blocked` then `done` in one read are two events, in
/// order, so the needs-you mark is made and the `done` is judged on its own.
#[test]
fn a_batch_reports_every_program_status_transition_in_order() {
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(
        &handles,
        "\x1b]7501;state=blocked:kind=permission\x07\x1b]7501;state=done\x07",
    );
    let states: Vec<_> =
        program_statuses(&batch).iter().map(|summary| summary.top.map(|top| top.state)).collect();
    assert_eq!(
        states,
        [Some(sonicterm_vt::vt::StatusState::Blocked), Some(sonicterm_vt::vt::StatusState::Done)],
        "each transition is its own event, in order"
    );
}

/// The emitted transitions do not depend on how the PTY split the bytes: one batch, two batches
/// cut at every byte boundary, and one byte per batch all emit the same summaries.
#[test]
fn program_status_transitions_do_not_depend_on_the_byte_split() {
    let bytes = FOUR_TRANSITIONS;
    let whole = statuses_over(bytes, &[]);
    assert_eq!(whole.len(), 4, "four transitions, four events");
    for cut in 1..bytes.len() {
        assert_eq!(statuses_over(bytes, &[cut]), whole, "split at byte {cut}");
    }
    let every_byte: Vec<usize> = (1..bytes.len()).collect();
    assert_eq!(statuses_over(bytes, &every_byte), whole, "one byte per batch");
}

/// A batch sends one `ProgramStatus` event per OSC 7501 change, in order, even when a query reply
/// splits it into several parser sections; a batch that changes no record (a query, an identical
/// report) sends none.
#[test]
fn a_batch_reports_each_program_status_change_across_reply_sections() {
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(
        &handles,
        "\x1b]7501;state=working\x07\x1b]7501;?\x07\x1b]7501;id=a:state=blocked\x07",
    );
    let states: Vec<_> =
        program_statuses(&batch).iter().map(|summary| summary.top.map(|top| top.state)).collect();
    assert_eq!(
        states,
        [
            Some(sonicterm_vt::vt::StatusState::Working),
            Some(sonicterm_vt::vt::StatusState::Blocked)
        ],
        "one event per change, in order"
    );
    assert!(program_statuses(&program_batch(&handles, "\x1b]7501;?\x07")).is_empty());
    let identical = program_batch(&handles, "\x1b]7501;id=a:state=blocked\x07");
    assert!(program_statuses(&identical).is_empty());
}

/// `count` id-less reports in one string, alternating `blocked` and `done`, starting blocked.
fn alternating_reports(count: usize) -> String {
    (0..count)
        .map(|index| {
            if index % 2 == 0 {
                "\x1b]7501;state=blocked:kind=permission\x07"
            } else {
                "\x1b]7501;state=done\x07"
            }
        })
        .collect()
}

/// A flood of 10,000 alternating reports in one read forwards at most the cap, opens with the
/// needs-you entry, so the mark is made, and ends in the final state.
#[test]
fn a_flood_of_reports_forwards_at_most_the_cap_and_keeps_the_mark_and_the_end() {
    let (_pane, handles) = pane_and_worker_handles();
    let sent = program_statuses(&program_batch(&handles, &alternating_reports(10_000)));
    assert!(sent.len() <= 64, "forwarded {} summaries, over the cap", sent.len());
    let state = |summary: &sonicterm_vt::vt::StatusSummary| summary.top.map(|top| top.state);
    assert_eq!(sent.first().map(state), Some(Some(sonicterm_vt::vt::StatusState::Blocked)));
    assert_eq!(sent.last().map(state), Some(Some(sonicterm_vt::vt::StatusState::Done)));
    let parser_now = handles.parser.lock().program_status_summary();
    assert_eq!(sent.last(), Some(&parser_now), "the last forwarded is the parser's state");
}

/// 100 working percentages around four needs-you edges: over the cap, so states are dropped, but
/// every needs-you entry and exit of the input survives, in order; each gap is counted on the
/// summary after it and in the worker's diagnostic total.
#[test]
fn a_capped_batch_keeps_every_needs_you_edge_and_counts_its_drops() {
    let working = |range: std::ops::Range<u32>| -> String {
        range.map(|percent| format!("\x1b]7501;state=working:progress={percent}\x07")).collect()
    };
    let bytes = [
        working(0..40),
        "\x1b]7501;state=blocked:kind=permission\x07".to_owned(),
        working(40..70),
        "\x1b]7501;state=error\x07\x1b]7501;state=done\x07".to_owned(),
        working(70..100),
    ]
    .concat();
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(&handles, &bytes);
    let sent = program_statuses(&batch);
    assert!(sent.len() <= 64, "forwarded {} summaries, over the cap", sent.len());
    let input = parser_statuses(&bytes);
    assert!(input.len() > 64, "the input is over the cap");
    assert_eq!(needs_edges(&sent), needs_edges(&input), "every needs-you edge, in order");
    // The id-less working after blocked replaces it, so the input enters and leaves twice.
    assert_eq!(needs_edges(&input), [true, false, true, false], "blocked, working, error, done");
    assert_eq!(sent.first().and_then(|summary| summary.top.map(|top| top.progress)), Some(Some(0)));
    assert_eq!(sent.last().and_then(|summary| summary.top.map(|top| top.progress)), Some(Some(99)));
    let skipped = skipped_counts(&batch);
    let dropped: u64 = skipped.iter().map(|&count| u64::from(count)).sum();
    assert_eq!(dropped as usize + sent.len(), input.len(), "every state is kept or counted");
    assert!(skipped.iter().any(|&count| count > 0), "the drop is flagged on what is forwarded");
    assert_eq!(handles.program_status_drops.get(), dropped, "the diagnostic total counts it");
}

/// A batch under the cap drops nothing: no summary is flagged and the counter stays zero.
#[test]
fn a_batch_under_the_cap_flags_and_counts_no_drop() {
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(&handles, FOUR_TRANSITIONS);
    assert_eq!(skipped_counts(&batch), [0, 0, 0, 0]);
    assert_eq!(handles.program_status_drops.get(), 0);
}

/// The flood through a real App: the background tab gets its needs-you mark, the pane ends in the
/// flood's final state, and the drops are counted and flagged.
#[test]
fn a_flood_of_reports_still_marks_the_background_tab_as_needing_you() {
    let mut app = App::new(
        sonicterm_cfg::theme::Theme::default(),
        sonicterm_cfg::config::Config::default(),
        sonicterm_cfg::keymap::Keymap::default(),
    );
    let window_id = app.__test_seed_child_window(&["front", "back"]);
    app.registry.windows.get_mut(&window_id).unwrap().tabs.activate(0);
    let back = app.registry.windows[&window_id].tab_states[1].active_pane;
    let handles = PaneVtHandles::from_pane_state(&app.registry.windows[&window_id].panes[&back])
        .with_pane_id(back);
    let batch = program_batch(&handles, &alternating_reports(10_000));
    assert!(skipped_counts(&batch).iter().any(|&count| count > 0), "the flood is flagged");
    assert!(handles.program_status_drops.get() > 0, "the flood is counted");
    for event in batch {
        if let UserEvent::ProgramStatus { pane_id, summary, .. } = event {
            app.note_program_status(pane_id, summary);
        }
    }
    let tab = &app.registry.windows[&window_id].tabs.tabs()[1];
    assert!(tab.kind_marks().needs_you.is_some(), "the needs-you mark is made");
    let stored = app.registry.pane_mut(back).unwrap().program_status;
    assert_eq!(stored.top.map(|top| top.state), Some(sonicterm_vt::vt::StatusState::Done));
}

/// The generations of `summaries`, in order.
fn generations(summaries: &[sonicterm_vt::vt::StatusSummary]) -> Vec<u64> {
    summaries.iter().map(|summary| summary.generation).collect()
}

/// 66 alternating reports fill the cap exactly with the first state and the newest edges: the
/// last state is itself an edge and is counted once, so generations 1 and 4 to 66 are forwarded.
/// Keeping the oldest edges instead would forward 1 to 63 and 66, so this pins the newest.
#[test]
fn a_capped_batch_fills_the_cap_with_the_newest_needs_you_edges() {
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(&handles, &alternating_reports(66));
    let expected: Vec<u64> = std::iter::once(1).chain(4..=66).collect();
    assert_eq!(generations(&program_statuses(&batch)), expected);
    assert_eq!(expected.len(), 64, "exactly the cap");
    let skipped = skipped_counts(&batch);
    assert_eq!(skipped[1], 2, "generations 2 and 3 are flagged on generation 4");
    assert_eq!(skipped.iter().sum::<u32>(), 2);
    assert_eq!(handles.program_status_drops.get(), 2);
}

/// 64 alternating reports fit and are all forwarded unflagged. 65 do not: the newest 62 edges
/// would open with generation 3, a blocked like the first, so it is dropped too (the app would
/// read blocked then blocked and miss the exit and re-entry), and 63 states are forwarded.
#[test]
fn reports_at_and_just_over_the_cap_forward_all_or_the_newest_edges() {
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(&handles, &alternating_reports(64));
    assert_eq!(generations(&program_statuses(&batch)), (1..=64).collect::<Vec<u64>>());
    assert!(skipped_counts(&batch).iter().all(|&count| count == 0));
    assert_eq!(handles.program_status_drops.get(), 0);

    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(&handles, &alternating_reports(65));
    let expected: Vec<u64> = std::iter::once(1).chain(4..=65).collect();
    assert_eq!(generations(&program_statuses(&batch)), expected);
    let skipped = skipped_counts(&batch);
    assert_eq!(skipped[1], 2, "generations 2 and 3 are flagged on generation 4");
    let dropped = u64::from(skipped.iter().sum::<u32>());
    assert_eq!(dropped, 65 - expected.len() as u64, "every dropped state is flagged");
    assert_eq!(handles.program_status_drops.get(), dropped);
}

/// 1,000 alternating reports: generation 1, then the newest 63, 938 to 1000. Generation 938 is a
/// done, a move away from the first blocked, so no edge is dropped for the opening rule, and the
/// 936 states between are flagged on it.
#[test]
fn a_thousand_reports_forward_the_first_and_the_newest_sixty_three() {
    let (_pane, handles) = pane_and_worker_handles();
    let batch = program_batch(&handles, &alternating_reports(1_000));
    let expected: Vec<u64> = std::iter::once(1).chain(938..=1000).collect();
    assert_eq!(generations(&program_statuses(&batch)), expected);
    assert_eq!(expected.len(), 64, "exactly the cap");
    let skipped = skipped_counts(&batch);
    assert_eq!(skipped[1], 936, "the drops are flagged on the first kept edge");
    assert_eq!(skipped.iter().sum::<u32>(), 936);
    assert_eq!(handles.program_status_drops.get(), 936);
}
