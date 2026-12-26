//! Pins the wheel gesture through the real main- and child-window handlers: a split motion adds up
//! across events on every route, and the pointer's one gesture ends when it reaches another window.

use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use winit::dpi::PhysicalPosition;
use winit::event::{MouseScrollDelta, TouchPhase};
use winit::window::WindowId;

use crate::app::App;

/// Rows of history each pane starts with, far more than any motion here crosses.
const HISTORY_ROWS: u64 = 60;

/// A main and a child window, each with one 80 x 24 pane under the pointer, whose view starts at row 20.
struct Fixture {
    app: App,
    main_pane: u64,
    child: WindowId,
    child_pane: u64,
}

impl Fixture {
    /// Both panes print the history, then `modes`, and publish what the handlers read.
    fn new(modes: &[u8]) -> Self {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        let main_pane = app.__test_seed_tab("main");
        let child = app.__test_seed_child_window(&["child"]);
        let area = sonicterm_ui::pane::Rect::new(0.0, 0.0, 800.0, 240.0);
        app.testing.test_viewport_override = Some((area, 10.0, 10.0));
        assert!(app.__test_set_child_pane_viewport(child, area, 10.0, 10.0));
        let child_pane = app.__test_child_active_pane(child).unwrap();
        app.__test_enable_pty_write_log();
        for window in app.registry.windows.values_mut() {
            window.cursor_pos = (25.0, 15.0);
            for pane in window.panes.values_mut() {
                let mut parser = pane.parser.lock();
                parser.advance("history\r\n".repeat(HISTORY_ROWS as usize).as_bytes());
                parser.advance(modes);
                pane.__test_publish_input_modes(&parser);
                drop(parser);
                pane.viewport_top_abs = Some(20);
            }
        }
        Self { app, main_pane, child, child_pane }
    }

    /// One trackpad event of `height_px` over the main or the child window's pane.
    fn wheel(&mut self, over_child: bool, height_px: f64) {
        let delta = MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, height_px));
        if over_child {
            let scrollbar = self.app.config.appearance.scrollbar;
            let input = App::handle_child_mouse_wheel(
                self.app.registry.windows.get_mut(&self.child).unwrap(),
                &mut self.app.interaction.wheel,
                (delta, TouchPhase::Moved),
                scrollbar,
            );
            // The window event router writes it the same way.
            if let Some((pane_id, bytes)) = input {
                self.app.write_to_pane(pane_id, bytes, crate::app::PtyInputSource::Wheel);
            }
        } else {
            self.app.handle_main_mouse_wheel(delta, TouchPhase::Moved);
        }
    }

    /// The row at the top of the main or the child window's pane.
    fn top(&self, over_child: bool) -> Option<u64> {
        let pane_id = if over_child { self.child_pane } else { self.main_pane };
        self.app.pane_by_id(pane_id).unwrap().viewport_top_abs
    }
}

/// 64 px move four 16 px lines in one event, in 4 or in 32, in a main and a child window, whether
/// the lines scroll history, become mouse reports or become cursor keys.
#[test]
fn a_split_motion_adds_up_through_the_window_handlers() {
    for (parts, height_px) in [(1, 64.0), (4, 16.0), (32, 2.0)] {
        for over_child in [false, true] {
            let mut fixture = Fixture::new(b"");
            (0..parts).for_each(|_| fixture.wheel(over_child, height_px));
            assert_eq!(fixture.top(over_child), Some(16), "{parts} events, child {over_child}");
            for (modes, line) in [
                (b"\x1b[?1003h\x1b[?1006h".as_slice(), b"\x1b[<64;3;2M".as_slice()),
                (b"\x1b[?1049h", b"\x1b[A"),
            ] {
                let mut fixture = Fixture::new(modes);
                (0..parts).for_each(|_| fixture.wheel(over_child, height_px));
                let pane = if over_child { fixture.child_pane } else { fixture.main_pane };
                let writes = fixture.app.__test_pty_write_log();
                assert!(writes.iter().all(|(pane_id, _)| *pane_id == pane), "{writes:?}");
                let sent: Vec<u8> = writes.into_iter().flat_map(|(_, bytes)| bytes).collect();
                assert_eq!(sent, line.repeat(4), "{parts} events, child {over_child}");
            }
        }
    }
}

/// Nudges that cross from one window to the other and back each answer, because the pointer left
/// the pane its last gesture moved.
#[test]
fn a_nudge_after_crossing_windows_answers() {
    let mut fixture = Fixture::new(b"");
    for (over_child, expected) in [(false, 19), (true, 19), (false, 18), (true, 18)] {
        fixture.wheel(over_child, 1.0);
        assert_eq!(fixture.top(over_child), Some(expected), "child {over_child}");
    }
}
