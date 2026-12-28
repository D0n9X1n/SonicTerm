//! What the log says when a pane's history no longer fits its memory budget.
//!
//! In its own test binary, so no other test reaches the log call without a subscriber first.

#![warn(clippy::min_ident_chars)]

use std::fmt::{Debug, Write};
use std::sync::{Arc, Mutex};

use sonicterm_grid::grid::Grid;
use sonicterm_vt::vt::Parser;
use tracing::field::{Field, Visit};
use tracing::{span, Event, Level, Metadata, Subscriber};

/// Keeps the level, message and field names of every event the parser logs.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

struct Fields(String);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        match field.name() {
            "message" => write!(self.0, " {value:?}"),
            name => write!(self.0, " {name}"),
        }
        .unwrap();
    }
}

impl Subscriber for Log {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= Level::WARN
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields(event.metadata().level().to_string());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

/// Rows whose cells each have an underline color of their own cost many times their width. The first cut is logged
/// with how much went, and no later one, however long the flood lasts.
#[test]
fn the_first_history_cut_is_logged_once() {
    let log = Log::default();
    let mut grid = Grid::new(200, 24);
    grid.set_scrollback_limit(100_000);
    let mut parser = Parser::new(grid);
    let row: String = (0..200).map(|red| format!("\x1b[4;58;2;{red};1;2mx")).collect();
    let row = row + "\r\n";
    tracing::subscriber::with_default(log.clone(), || {
        parser.advance(b"short\r\n".repeat(1_000).as_slice());
        assert!(log.0.lock().unwrap().is_empty());
        for _ in 0..40 {
            parser.advance(row.repeat(100).as_bytes());
        }
    });
    let first_cut = parser.grid().budget_trimmed_rows();
    assert!(first_cut > 512, "the flood must cut history more than once");
    assert_eq!(
        *log.0.lock().unwrap(),
        ["WARN scrollback is cut to fit its memory budget; a higher [terminal] scrollback keeps no \
          more rows kept_rows dropped_rows"]
    );
}
