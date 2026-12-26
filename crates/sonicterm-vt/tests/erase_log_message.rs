//! What the `sonicterm_vt::erase` debug log says when it is on: the cells an erase blanks.
//!
//! In its own test binary, because `erase_log_allocations` measures the same call sites with the
//! log off.

#![warn(clippy::min_ident_chars)]

use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use sonicterm_grid::grid::Grid;
use sonicterm_vt::vt::Parser;
use tracing::field::{Field, Visit};
use tracing::{span, Event, Metadata, Subscriber};

/// Keeps the message of every event the erase target logs.
#[derive(Clone, Default)]
struct EraseLog(Arc<Mutex<Vec<String>>>);

impl Visit for EraseLog {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        if field.name() == "message" {
            self.0.lock().unwrap().push(format!("{value:?}"));
        }
    }
}

impl Subscriber for EraseLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "sonicterm_vt::erase"
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

/// Each erase logs the cursor, the grid size and the exact cells its mode blanks.
#[test]
fn an_enabled_erase_log_names_the_cells_it_blanks() {
    let log = EraseLog::default();
    let mut parser = Parser::new(Grid::new(8, 4));
    tracing::subscriber::with_default(log.clone(), || {
        parser.advance(b"\x1b[2;3H\x1b[K\x1b[1K\x1b[2K\x1b[J\x1b[1J\x1b[2J");
    });
    let messages = log.0.lock().unwrap().clone();
    let context = "cursor=(1,2), grid_size=(4,8), will_blank=";
    let expected = [
        ("CSI 0K", "cells (1,2)..(1,7)"),
        ("CSI 1K", "cells (1,0)..(1,2) inclusive"),
        ("CSI 2K", "cells (1,0)..(1,7)"),
        ("CSI 0J", "rows (1,2)..(1,7) + (2,0)..(3,7)"),
        ("CSI 1J", "(0,0)..(1,2) inclusive"),
        ("CSI 2J", "entire screen"),
    ];
    assert_eq!(messages, expected.map(|(name, cells)| format!("{name}: {context}{cells}")));
}
