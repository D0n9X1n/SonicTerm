use super::*;

// A prepared literal miss needs at most one allocation each for leads, folded scalars,
// owners and starts. Equal-width rows reuse them; no match or candidate storage is needed.
#[test]
fn search_literal_scratch_is_bounded_per_refresh() {
    use crate::lib_tests::CountAllocations;

    let control = CountAllocations::start();
    let cold = std::hint::black_box(vec![0_u8; 40]);
    assert!(control.count() > 0);
    drop(control);
    drop(cold);

    let counts = [40, 80, 128, 256].map(|width| {
        let line = vec![b'X'; usize::from(width)];
        let [single, many, cursor, empty] = [(1, "needle"), (32, "needle"), (0, "needle"), (1, "")]
            .map(|(changed, query)| {
                let mut parser = Parser::new(Grid::new(width, 32));
                let mut search = SearchState::new();
                search.bind_pane(7);
                search.set_query(query, parser.grid());
                assert!(search.matches.is_empty());
                if changed == 0 {
                    parser.grid_mut().goto(1, 1);
                }
                for row in 0..changed {
                    parser.grid_mut().goto(row, 0);
                    parser.advance(&line);
                }
                let grid = parser.grid();
                let before = search.work();
                let stamps = search.stamp_checks();
                let counter = CountAllocations::start();
                let refreshed = prepare_search(&mut search, 7, grid, 0);
                let calls = counter.count();
                drop(counter);

                assert!(refreshed && search.matches.is_empty() && search.current.is_none());
                let scanned = if query.is_empty() { 0 } else { u64::from(changed) };
                let mut expected = before;
                expected.rows_scanned += scanned;
                expected.comparisons += scanned * u64::from(width);
                expected.scratch_growths += u64::from(scanned != 0);
                assert_eq!(search.work(), expected);
                assert_eq!(search.stamp_checks() - stamps, if query.is_empty() { 0 } else { 32 });
                calls
            });
        assert_eq!((cursor, empty), (0, 0));
        assert_eq!(single, many, "width {width}");
        single
    });
    assert!(counts.iter().all(|&calls| calls <= 4), "allocation counts: {counts:?}");
}

// One scalar per lead needs only a lead record, a scalar and two indices. A wide
// continuation contributes none of them, even when the row fills the grid width.
#[test]
fn search_literal_scratch_peak_tracks_leads_not_columns() {
    use crate::lib_tests::CountAllocations;
    use std::mem::size_of;

    let per_lead = size_of::<(u16, bool)>() + size_of::<char>() + 2 * size_of::<usize>();
    for width in [40, 4096] {
        for (glyph, advance) in [("X", 1), ("界", 2)] {
            let mut parser = Parser::new(Grid::new(width, 1));
            let mut search = SearchState::new();
            search.bind_pane(7);
            search.set_query("needle", parser.grid());
            let leads = usize::from(width) / advance;
            parser.advance(glyph.repeat(leads).as_bytes());
            let before = search.work();
            let counter = CountAllocations::start();
            let refreshed = prepare_search(&mut search, 7, parser.grid(), 0);
            let peak = counter.peak_bytes();
            drop(counter);

            assert!(refreshed && search.matches.is_empty());
            assert_eq!(search.work().comparisons - before.comparisons, leads as u64);
            assert!(peak <= leads * per_lead, "{glyph} at width {width}: {peak} bytes");
        }
    }
}

// A later row can expand beyond its column count when İ folds to two scalars. The next
// short row must reuse clean maps, including NFC composition and the wide trailing cell.
#[test]
fn search_literal_scratch_keeps_expanding_fold_and_wide_spans() {
    use sonicterm_ui::search::{find_in_grid, MatchRange};

    let mut parser = Parser::new(Grid::new(40, 3));
    let mut search = SearchState::new();
    search.bind_pane(7);
    search.set_query("i\u{307}é界", parser.grid());
    parser.advance(b"plain\r\n");
    parser.advance("İ".repeat(35).as_bytes());
    parser.advance("İe\u{301}界\r\nİé界".as_bytes());
    let before = search.work();
    assert!(prepare_search(&mut search, 7, parser.grid(), 0));
    assert_eq!(search.work().rows_scanned - before.rows_scanned, 3);
    assert_eq!(search.work().full_scans, before.full_scans);
    assert_eq!(search.work().matcher_builds, before.matcher_builds);
    assert_eq!(search.matches, find_in_grid(parser.grid(), &search.query, false));
    assert_eq!(
        search.matches,
        [
            MatchRange { row: 1, col_start: 35, col_end: 39 },
            MatchRange { row: 2, col_start: 0, col_end: 4 },
        ]
    );
}
