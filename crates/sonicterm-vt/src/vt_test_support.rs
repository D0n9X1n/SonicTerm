use super::{HyperlinkId, MediaEvent, Parser, VtEvent};

pub(super) fn row_text(parser: &Parser, row: u16) -> String {
    parser.grid().row(row).iter().map(|cell| cell.ch).collect()
}

pub(super) fn only_media(events: Vec<VtEvent>) -> MediaEvent {
    let mut media = events.into_iter().filter_map(|event| match event {
        VtEvent::Media(media) => Some(media),
        _ => None,
    });
    let event = media.next().expect("one media event");
    assert!(media.next().is_none(), "expected exactly one media event");
    event
}

/// Link handles are process-unique, so a handle is compared by the client id and URI it names. A
/// reset empties the registry while history keeps its cells, so a handle that names nothing any
/// more stays distinct from having no link.
pub(super) fn link(
    parser: &Parser,
    handle: Option<HyperlinkId>,
) -> Option<Option<&sonicterm_grid::hyperlink::Hyperlink>> {
    handle.map(|handle| parser.hyperlinks().lookup(handle))
}

/// Every effect of printed output a caller can observe: the cells of the screen and history, the
/// cursor, the change counters a renderer reads, the tap and the character REP repeats.
pub(super) fn assert_same_output(actual: &Parser, expected: &Parser, context: &str) {
    assert_eq!(
        actual.performer.last_printed_char, expected.performer.last_printed_char,
        "{context}: the character REP repeats"
    );
    assert_eq!(actual.output_tap_since(0), expected.output_tap_since(0), "{context}: tap");
    assert_eq!(
        link(actual, actual.current_hyperlink()),
        link(expected, expected.current_hyperlink()),
        "{context}: open link"
    );
    let (grid, reference) = (actual.grid(), expected.grid());
    assert_eq!(grid.cursor, reference.cursor, "{context}: cursor");
    assert_eq!(grid.pending_wrap(), reference.pending_wrap(), "{context}: pending wrap");
    assert_eq!(grid.autowrap(), reference.autowrap(), "{context}: autowrap");
    assert_eq!(grid.semantic(), reference.semantic(), "{context}: shell state");
    if actual.performer.unseen_bytes == expected.performer.unseen_bytes {
        // Text that was never written advances no counter for its characters.
        assert_eq!(grid.revision(), reference.revision(), "{context}: revision");
        assert_eq!(grid.content_seq(), reference.content_seq(), "{context}: content sequence");
        let (stamps, others) = (grid.dirty_generation(), reference.dirty_generation());
        assert_eq!(stamps, others, "{context}: dirty stamps");
    }
    assert!(grid.dirty_rows().eq(reference.dirty_rows()), "{context}: dirty rows");
    assert_eq!(grid.lines_scrolled(), reference.lines_scrolled(), "{context}: scrolls");
    assert_eq!(grid.scrollback_len(), reference.scrollback_len(), "{context}: history rows");
    for row in 0..grid.scrollback_len() as u64 + u64::from(grid.rows) {
        let mut line = grid.row_at_abs(row).unwrap().clone();
        let other_line = reference.row_at_abs(row).unwrap();
        for (cell, other) in line.iter_mut().zip(other_line.iter()) {
            assert_eq!(
                link(actual, cell.hyperlink()),
                link(expected, other.hyperlink()),
                "{context}: link in row {row}"
            );
            if cell.hyperlink().is_some() {
                // The links name the same target, so the reference's handle stands for both.
                cell.set_hyperlink(other.hyperlink());
            }
        }
        // Line equality covers every cell, its flags and the incoming soft-wrap mark.
        assert_eq!(&line, other_line, "{context}: row {row}");
        assert_eq!(
            line.wrap_padded(),
            other_line.wrap_padded(),
            "{context}: padding above row {row}"
        );
    }
}

/// Every row of the screen and history carries the same content stamp.
pub(super) fn assert_same_row_stamps(actual: &Parser, expected: &Parser, context: &str) {
    let stamps = |parser: &Parser| -> Vec<Option<u64>> {
        let grid = parser.grid();
        let rows = grid.scrollback_len() as u64 + u64::from(grid.rows);
        (0..rows).map(|row| grid.row_content_seq_at_abs(row)).collect()
    };
    assert_eq!(stamps(actual), stamps(expected), "{context}: row stamps");
}
