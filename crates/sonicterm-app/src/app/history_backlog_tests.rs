//! When the VT worker owes history a packing pass, how long it waits, and when the pass ends.

use super::*;
use sonicterm_grid::grid::Grid;
use sonicterm_vt::vt::CaptureStagingPool;
use std::cell::Cell;

const IDLE: Duration = Duration::from_secs(1);

/// A parser whose history holds more styled rows than one packing block covers. Styled rows leave
/// the screen trimmed, and the batch that wrote them packs only a few. Their text repeats enough
/// letters for packing to pay.
fn flooded_parser() -> Mutex<Parser> {
    let mut parser =
        Parser::new_with_staging_pool(Grid::new(120, 10), None, CaptureStagingPool::new());
    let flood: String =
        (0..600).map(|line| format!("\x1b[31m{} {line}\x1b[0m\r\n", "word ".repeat(10))).collect();
    parser.advance(flood.as_bytes());
    Mutex::new(parser)
}

fn unpacked_rows(parser: &Mutex<Parser>) -> usize {
    parser.lock().grid().scrollback_trimmed_rows()
}

// A batch that may scroll more rows than its own pass packs arms the backlog. An echo never does,
// and it does not disarm one either; it only restarts the pause packing waits for.
#[test]
fn a_batch_of_lines_arms_the_backlog_and_an_echo_does_not() {
    let start = Instant::now();
    let later = start + HistoryBacklog::QUIET / 2;
    let mut backlog = HistoryBacklog::default();
    backlog.receive(1, start);
    backlog.receive(HistoryBacklog::PACKED_BATCH_BYTES, start);
    assert_eq!(backlog.pending_since, None);
    backlog.receive(HistoryBacklog::PACKED_BATCH_BYTES + 1, start);
    assert_eq!(backlog.pending_since, Some(start));
    backlog.receive(1, later);
    assert_eq!(backlog.pending_since, Some(later));
}

// The backlog wakes an idle worker early only while it is armed, no later than the pause it waits
// for, and never delays a nearer wake.
#[test]
fn the_wait_is_shortened_only_while_armed() {
    let start = Instant::now();
    let near = HistoryBacklog::QUIET / 2;
    let mut backlog = HistoryBacklog::default();
    assert_eq!(backlog.wait(start, IDLE), IDLE);
    backlog.receive(usize::MAX, start);
    assert_eq!(backlog.wait(start, IDLE), HistoryBacklog::QUIET);
    assert_eq!(backlog.wait(start + near, IDLE), HistoryBacklog::QUIET - near);
    assert_eq!(backlog.wait(start, near), near);
}

// Output that arrives between two blocks ends the pass with the backlog still armed. The next
// quiet pass packs the rest, disarms the backlog and restores the idle wait.
#[test]
fn packing_stops_for_output_and_clears_when_done() {
    let start = Instant::now();
    let paused = start + HistoryBacklog::QUIET;
    let parser = flooded_parser();
    let flooded = unpacked_rows(&parser);
    assert!(flooded > 500, "the flood left its rows unpacked");
    let mut backlog = HistoryBacklog::default();
    backlog.receive(usize::MAX, start);
    // A redraw's own short wait ends first; that is not the pause packing needs.
    backlog.on_quiet(&parser, start + Duration::from_millis(3), || true);
    assert_eq!(unpacked_rows(&parser), flooded, "packing started before output paused");
    let checks = Cell::new(0);
    backlog.on_quiet(&parser, paused, || {
        checks.set(checks.get() + 1);
        checks.get() == 1
    });
    assert_eq!(checks.get(), 2, "one block, then the check that sees output");
    let interrupted = unpacked_rows(&parser);
    assert!(interrupted < flooded, "the first block was packed");
    assert_eq!(backlog.wait(start, IDLE), HistoryBacklog::QUIET);

    backlog.on_quiet(&parser, paused, || true);
    assert!(unpacked_rows(&parser) < interrupted, "the rest was packed");
    assert_eq!(backlog.wait(paused, IDLE), IDLE);
}

// Many small batches of colored lines leave as many rows behind as one large batch, so they must
// arm the backlog too, or those rows stay unpacked until the next output.
#[test]
fn small_batches_of_colored_lines_are_packed_after_the_pause() {
    let start = Instant::now();
    let parser = Mutex::new(Parser::new_with_staging_pool(
        Grid::new(120, 10),
        None,
        CaptureStagingPool::new(),
    ));
    let batch = format!("\x1b[31m{}", format!("{}\r\n", "abcd".repeat(5)).repeat(44));
    assert!(batch.len() < 1024);
    let mut backlog = HistoryBacklog::default();
    for _ in 0..10 {
        backlog.receive(batch.len(), start);
        parser.lock().advance(batch.as_bytes());
    }
    backlog.on_quiet(&parser, start + HistoryBacklog::QUIET, || true);
    assert_eq!(backlog.wait(start, IDLE), IDLE, "nothing is left to pack");
    assert!(!parser.lock().grid_mut().compact_cold_history());
}

// An unarmed backlog neither checks for output nor takes the parser, so a quiet wake costs an idle
// pane nothing.
#[test]
fn an_unarmed_backlog_leaves_the_parser_alone() {
    let parser = flooded_parser();
    let held = parser.lock();
    HistoryBacklog::default().on_quiet(&parser, Instant::now(), || panic!("nothing to pack"));
    drop(held);
}
