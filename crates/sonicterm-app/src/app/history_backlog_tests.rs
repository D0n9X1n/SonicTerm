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

// Only a batch large enough to outrun its own packing arms the backlog. An echo never does, and
// it does not disarm one either.
#[test]
fn a_large_batch_arms_the_backlog_and_an_echo_does_not() {
    let mut backlog = HistoryBacklog::default();
    backlog.receive(1);
    backlog.receive(HistoryBacklog::FLOOD_BATCH_BYTES);
    assert!(!backlog.pending);
    backlog.receive(HistoryBacklog::FLOOD_BATCH_BYTES + 1);
    assert!(backlog.pending);
    backlog.receive(1);
    assert!(backlog.pending);
}

// The backlog wakes an idle worker early only while it is armed, and never delays a nearer wake.
#[test]
fn the_wait_is_shortened_only_while_armed() {
    let near = HistoryBacklog::QUIET / 2;
    let mut backlog = HistoryBacklog::default();
    assert_eq!(backlog.wait(IDLE), IDLE);
    backlog.receive(usize::MAX);
    assert_eq!(backlog.wait(IDLE), HistoryBacklog::QUIET);
    assert_eq!(backlog.wait(near), near);
}

// Output that arrives between two blocks ends the pass with the backlog still armed. The next
// quiet pass packs the rest, disarms the backlog and restores the idle wait.
#[test]
fn packing_stops_for_output_and_clears_when_done() {
    let parser = flooded_parser();
    let flooded = unpacked_rows(&parser);
    assert!(flooded > 500, "the flood left its rows unpacked");
    let mut backlog = HistoryBacklog::default();
    backlog.receive(usize::MAX);
    let checks = Cell::new(0);
    backlog.on_quiet(&parser, || {
        checks.set(checks.get() + 1);
        checks.get() == 1
    });
    assert_eq!(checks.get(), 2, "one block, then the check that sees output");
    let interrupted = unpacked_rows(&parser);
    assert!(interrupted < flooded, "the first block was packed");
    assert_eq!(backlog.wait(IDLE), HistoryBacklog::QUIET);

    backlog.on_quiet(&parser, || true);
    assert!(unpacked_rows(&parser) < interrupted, "the rest was packed");
    assert_eq!(backlog.wait(IDLE), IDLE);
}

// An unarmed backlog neither checks for output nor takes the parser, so a quiet wake costs an idle
// pane nothing.
#[test]
fn an_unarmed_backlog_leaves_the_parser_alone() {
    let parser = flooded_parser();
    let held = parser.lock();
    HistoryBacklog::default().on_quiet(&parser, || panic!("nothing to pack"));
    drop(held);
}
