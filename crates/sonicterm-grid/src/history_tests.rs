use super::*;
use sonicterm_types::{Cell, CellFlags, Color};

/// The stamp ceiling is conservative after draining a prefix and exact after a full row pass.
/// A donor line can carry a much newer stamp than the receiving grid's current sequence.
#[test]
fn imported_stamp_ceiling_tracks_push_drain_and_row_updates() {
    let mut donor = row(4, 'a', 0);
    donor.set_content_seq(100);
    let mut history = History::from_rows(VecDeque::from([donor.clone()]));
    assert_eq!(history.stamp_ceiling(), 100);
    history.push_back(RowSlot::Owned(row(4, 'b', 0)));
    drop(history.drain_front(1));
    assert!(history.stamp_ceiling() >= history.get(0).unwrap().content_seq());
    history.update_each(|line| {
        line.edit().set_content_seq(3);
        true
    });
    assert_eq!(history.stamp_ceiling(), 3);
    history.push_back(RowSlot::Owned(donor));
    assert_eq!(history.stamp_ceiling(), 100);
}

/// A row of `width` cells, every `link_every`th carrying a rare-attribute box (0 for none).
fn row(width: usize, glyph: char, link_every: usize) -> Line {
    let cells = (0..width)
        .map(|column| {
            let mut cell = Cell::plain(glyph, Color::Default, Color::Default, CellFlags::empty());
            if link_every > 0 && column % link_every == 0 {
                // A hyperlink is a rare attribute, so the cell allocates its box.
                cell.set_hyperlink(Some(crate::hyperlink::HyperlinkId(7)));
            }
            cell
        })
        .collect();
    Line::from_flat(cells)
}

/// Pushes, front drains (consumed or not), in-place changes and shrinks keep the totals equal to
/// a fresh sum over the rows after every operation, for flat, clustered, trimmed and packed rows with and
/// without rare-attribute boxes.
#[test]
fn every_operation_keeps_the_totals_exact() {
    let mut history = History::default();
    assert!(history.totals_match_rows());
    let mut packed_rows = 0;
    for index in 0..40 {
        let mut line = row(10 + index % 7, if index % 3 == 0 { ' ' } else { 'x' }, index % 4);
        if index % 5 == 0 {
            // Clustered storage, as the scroll path stores a uniform row.
            let _ = line.compress_releasing();
        } else if index % 5 == 1 {
            // Trimmed storage, as the scroll path stores a row with a blank tail.
            let _ = line.try_trim();
        } else if index % 5 == 2 {
            // Packed storage, as the scroll path stores default text.
            let _ = line.compact_for_history(&mut None, &mut crate::line::RowBuffers::default());
            packed_rows += usize::from(line.packed());
        }
        history.push_back(RowSlot::Owned(line));
        assert!(history.totals_match_rows(), "after push {index}");
    }
    assert!(packed_rows > 0, "some rows must reach the packed form");
    // A drain counts from its creation, whether its rows are consumed, reused or dropped.
    let reused = history.drain_front(3).next();
    assert!(history.totals_match_rows(), "after a partially consumed drain");
    drop(history.drain_front(2));
    assert!(history.totals_match_rows(), "after an unconsumed drain");
    history.push_back(reused.expect("a drained row"));
    assert!(history.totals_match_rows(), "after pushing a reused row");
    history.update_each(|line| {
        line.edit().resize(31, Cell::default());
        false
    });
    assert!(history.totals_match_rows(), "after widening every row");
    history.update_each(|line| {
        line.edit()
            .resize(4, Cell::plain('w', Color::Indexed(2), Color::Default, CellFlags::empty()));
        false
    });
    assert!(history.totals_match_rows(), "after narrowing every row");
    history.shrink_rows();
    assert!(history.totals_match_rows(), "after shrinking every row");
    history.compact_spine();
    assert!(history.totals_match_rows(), "after compacting the spine");
    drop(history.drain_front(history.len()));
    assert_eq!(history.totals(), RowCost::default(), "an emptied history retains nothing");
}

/// `update_each` reports whether any call returned true, so a caller can tell whether its change
/// touched a row.
#[test]
fn update_each_reports_whether_any_row_changed() {
    let mut history = History::from_rows([row(4, 'a', 0), row(4, 'b', 0)].into_iter().collect());
    assert!(!history.update_each(|_| false));
    assert!(history.update_each(|line| line.read()[0].ch == 'b'));
}

/// Doubling the ring of a long history would reserve megabytes of empty slots, which the budget counts.
#[test]
fn a_long_history_reserves_few_empty_slots() {
    let mut history = History::default();
    for _ in 0..20_000 {
        history.push_back(RowSlot::Owned(Line::flat_filled(1, Cell::default())));
        assert!(history.capacity() <= (history.len() * 2).max(4));
        assert!(history.len() < 4_096 || history.capacity() <= history.len() * 9 / 8 + 1);
    }
}
