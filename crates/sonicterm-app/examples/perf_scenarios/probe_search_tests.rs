//! The independent search oracle must not credit a similarly sized stale result.

use super::*;
use sonicterm_ui::search::MatchRange;

/// The two edits have the same term and history prefixes. The output case additionally needs both
/// real burst markers, their ordered spans, and the viewport-selected result (not merely a count).
#[test]
fn search_history_rejects_stale_order_width_selection_and_missing_output() {
    let seed = 1;
    let pulses = [Some(2055), Some(2061)];
    let mut search = SearchState::new();
    search.set_query("~s1", &Grid::new(80, 24));
    search.scrollback_len = 2041;
    search.matches =
        [1025, 2048, 2055, 2061].map(|row| MatchRange { row, col_start: 0, col_end: 3 }).to_vec();
    search.current = Some(1);
    assert!(correct_matches(SearchCase::RevisionEdit, &search, seed, pulses));
    assert!(!correct_matches(SearchCase::RevisionEdit, &search, seed, [pulses[0], None]));
    search.matches.swap(2, 3);
    assert!(!correct_matches(SearchCase::RevisionEdit, &search, seed, pulses));
    search.matches.swap(2, 3);
    search.matches[1].col_end = 2;
    assert!(!correct_matches(SearchCase::RevisionEdit, &search, seed, pulses));
    search.matches[1].col_end = 3;
    search.matches.truncate(3);
    search.current = Some(2);
    assert!(!correct_matches(SearchCase::Revision, &search, seed, pulses));
    search.current = Some(1);
    assert!(correct_matches(SearchCase::Revision, &search, seed, pulses));
    search.matches.truncate(2);
    assert!(correct_matches(SearchCase::Edit, &search, seed, [None; 2]));
}

/// The final marker may be parsed while an echo's PaneOutput is outstanding: its publication
/// then wakes nobody. Only a marker read *after* servicing that event can authorize the edit.
#[test]
fn search_history_acknowledges_coalesced_output_before_looking_for_the_edit_marker() {
    let callback = super::super::probe_tests::method("user_event_turn");
    let acknowledge =
        callback.find("app.user_event(active, event)").expect("production acknowledgement");
    let readiness = callback.find("self.wait_for_search_pulse(event_loop)").expect("marker read");
    assert!(
        acknowledge < readiness,
        "the final coalesced flush can land between the marker read and acknowledgement"
    );
    let dispatch = super::super::probe_tests::method_in(
        include_str!("probe_search.rs"),
        "wait_for_search_pulse",
    );
    let edit = dispatch.find("self.search_commit(event_loop").expect("production edit");
    let replace = dispatch.find("window.request_redraw()").expect("native redraw replacement");
    assert!(edit < replace, "a replacement must not refresh the old query");
}

/// Emulate an early echo redraw, a busy post-ack read, then the coalesced marker in a real parser.
/// Neither an expired read, an already-refreshed term, nor scheduling the replacement can certify a frame.
#[test]
fn search_history_withheld_redraw_requires_the_pending_marker_and_never_credits_its_wake() {
    let (mut probe, pane_id) = super::super::probe_tests::typing_probe("S8", "history");
    probe.role_panes.push(pane_id);
    assert!(probe.app.run_action(&Action::OpenSearch));
    let before = probe.main_search().unwrap().work();
    probe.search_trial = Some(SearchTrial {
        case: SearchCase::RevisionEdit,
        before,
        stimulus: None,
        redraw_withheld: false,
        deadline: Instant::now() + Duration::from_secs(5),
        presented: None,
        receipt: None,
    });
    assert!(probe.defer_search_redraw());
    assert_eq!(probe.ready_search_edit(), Ok(None), "the PTY echo alone cannot arm the edit");
    let parser = Arc::clone(&probe.role_pane(0).unwrap().parser);
    let guard = parser.lock();
    probe.search_trial.as_mut().unwrap().deadline = Instant::now();
    assert!(
        probe.ready_search_edit().is_err(),
        "lock contention is bounded, not mistaken for absent output"
    );
    drop(guard);
    probe.search_trial.as_mut().unwrap().deadline = Instant::now() + Duration::from_secs(5);
    assert!(probe.app.__test_advance_pane_parser(pane_id, b"\r\n~s12!two\r\n"));
    assert_eq!(probe.ready_search_edit(), Ok(Some(true)), "the held native redraw needs replacing");
    let revision = parser.lock().grid().revision();
    let main = probe.app.main_mut().unwrap();
    let tab = main.tabs.active_index();
    main.tab_states[tab].search.as_mut().unwrap().last_revision = revision;
    assert!(
        probe.ready_search_edit().is_err(),
        "an intervening refresh invalidates the combined case"
    );
    let trial = probe.search_trial.as_mut().unwrap();
    trial.stimulus = Some(Instant::now());
    assert!(trial.presented.is_none() && trial.receipt.is_none());
    assert!(!probe.defer_search_redraw(), "the replacement must reach the real app");
    assert_eq!(
        probe.ready_search_edit(),
        Ok(None),
        "a later output notification cannot replay the edit"
    );
}
