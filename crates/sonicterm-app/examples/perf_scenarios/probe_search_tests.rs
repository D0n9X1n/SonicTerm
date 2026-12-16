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

/// A dense stream evicts the first seed rows. A revision preserves focus on the same text,
/// whereas the following edit focuses the first match in the live viewport again.
#[test]
fn dense_search_checks_eviction_progress_and_every_retained_coordinate() {
    let mut search = SearchState::new();
    search.set_query("~s1", &Grid::new(80, 24));
    search.scrollback_len = 1024;
    search.matches =
        (0..1040).chain([1045]).map(|row| MatchRange { row, col_start: 0, col_end: 3 }).collect();
    search.current = Some(1018);
    let first = [Some(1045), None];
    let before = DenseStart { evicted: 1003, focus: Some(1024) };
    let check = |state: &SearchState, evicted, markers| {
        before.verify(SearchCase::Revision, state, 2049, evicted, markers)
    };
    assert_eq!(check(&search, 1009, first), Some((6, 1040)));
    assert_eq!(check(&search, 1003, first), None);
    assert_eq!(check(&search, 1009, [None; 2]), None);
    search.matches.swap(410, 411);
    assert_eq!(check(&search, 1009, first), None);
    search.matches.swap(410, 411);
    search.current = Some(1024);
    assert_eq!(check(&search, 1009, first), None);
    let second = [Some(1039), Some(1045)];
    search.matches = (0..1034)
        .chain([1039, 1045])
        .map(|row| MatchRange { row, col_start: 0, col_end: 3 })
        .collect();
    let before = DenseStart { evicted: 1009, focus: Some(1024) };
    assert_eq!(
        before.verify(SearchCase::RevisionEdit, &search, 2049, 1015, second),
        Some((6, 1034))
    );
    search.matches[500].col_end = 2;
    assert_eq!(before.verify(SearchCase::RevisionEdit, &search, 2049, 1015, second), None);
}

/// Requested dimensions are not a witness. Accept a stable host-adjusted grid, but never
/// a changed size, a pinned viewport, or a screen too short to retain a visible seed hit.
#[test]
fn dense_search_uses_the_recorded_live_grid() {
    for cols in [90, 102] {
        let mut grid = Grid::new(cols, 20);
        grid.set_scrollback_limit(1024);
        for _ in 0..1030 {
            grid.scroll_up(1);
        }
        assert!(dense_grid_matches(&grid, Some((cols, 20)), None));
        assert!(!dense_grid_matches(&grid, Some((80, 24)), None));
        assert!(!dense_grid_matches(&grid, Some((cols, 20)), Some(0)));
        assert!(!dense_grid_matches(&grid, None, None));
        let mut search = SearchState::new();
        search.set_query("~s", &grid);
        search.scrollback_len = 1024;
        search.matches =
            (0..1042).map(|row| MatchRange { row, col_start: 0, col_end: 2 }).collect();
        search.current = Some(1024);
        let before = DenseStart { evicted: 1007, focus: None };
        assert_eq!(
            before.verify(SearchCase::Prime, &search, 2049, 1007, [None; 2]),
            Some((0, 1042))
        );
        search.visible_rows = 18;
        assert_eq!(before.verify(SearchCase::Prime, &search, 2049, 1007, [None; 2]), None);
    }
}

/// Feed the complete role stream through a real parser. The absolute sentinel stays fixed
/// while every marker and the selected match move relative to the retained history.
#[test]
fn dense_search_verifies_the_five_steps_against_parsed_output() {
    use SearchCase::{Edit, Prime, Reprime, Revision, RevisionEdit};
    for (cols, rows) in [(80, 24), (90, 20), (102, 20)] {
        let (mut probe, pane) = super::super::probe_tests::typing_probe("S8", "dense-stream");
        probe.role_panes.push(pane);
        let parser = Arc::clone(&probe.role_pane(0).unwrap().parser);
        let mut guard = parser.lock();
        guard.resize(cols, rows);
        guard.grid_mut().set_scrollback_limit(1024);
        drop(guard);
        let mut seed = b"~s1 dense\r\n".repeat(2048);
        seed.extend_from_slice(b"PERF_DONE 0 test\r\n");
        assert!(probe.app.__test_advance_pane_parser(pane, &seed));
        let sentinel = line_row_on_screen(parser.lock().grid(), "PERF_DONE").unwrap();
        let mut search = SearchState::new();
        for case in [Prime, Edit, Revision, Reprime, RevisionEdit] {
            let before = DenseStart {
                evicted: parser.lock().grid().scrollback_evicted(),
                focus: search.current_match().map(|hit| hit.row),
            };
            if matches!(case, Revision | RevisionEdit) {
                let marker = workload::SEARCH_PULSES[usize::from(case == RevisionEdit)];
                let burst = format!("\r\nbatch-a\r\nbatch-b\r\nbatch-c\r\nbatch-d\r\n{marker}\r\n");
                assert!(probe.app.__test_advance_pane_parser(pane, burst.as_bytes()));
            }
            let held = parser.lock();
            let grid = held.grid();
            search.maybe_refresh_for_revision(grid);
            if case != Revision {
                if matches!(case, Prime | Reprime) {
                    search.set_query("~s", grid);
                } else {
                    search.input_str("1", grid);
                }
                search.anchor_to_viewport(grid.scrollback_len() as u64);
            }
            let evicted = grid.scrollback_evicted();
            let pulses = workload::SEARCH_PULSES
                .map(|marker| line_row_on_screen(grid, marker).map(|row| row - evicted));
            assert_eq!(
                search.matches,
                sonicterm_ui::search::find_in_grid(grid, &search.query, false)
            );
            assert!(
                before.verify(case, &search, sentinel, evicted, pulses).is_some(),
                "{case:?} {cols}x{rows}"
            );
        }
    }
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
        dense: None,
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
