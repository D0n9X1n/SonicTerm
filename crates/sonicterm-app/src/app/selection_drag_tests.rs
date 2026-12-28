use super::*;
use crate::app::redraw::DueCause;
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_ui::selection::Selection;
use winit::{
    dpi::PhysicalPosition,
    event::{DeviceId, ElementState, MouseButton, WindowEvent},
    keyboard::ModifiersState,
};

/// A 20x5 pane of 10x20 px cells showing the end of `line 00` to `line 39`, in the main window or
/// a child, driven through the real window events.
pub(in crate::app) struct DragWindow {
    pub(in crate::app) app: App,
    pub(in crate::app) window: WindowId,
    pub(in crate::app) pane: u64,
}

impl DragWindow {
    pub(in crate::app) fn new(in_child: bool) -> Self {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        let main_pane = app.__test_seed_tab("main");
        let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 200.0, 100.0);
        app.__test_set_main_pane_viewport(outer, 10.0, 20.0);
        let (window, pane) = if in_child {
            let window = app.__test_seed_child_window(&["child"]);
            app.__test_set_child_pane_viewport(window, outer, 10.0, 20.0);
            (window, app.registry.windows[&window].tab_states[0].active_pane)
        } else {
            // When: `in_child` is false, the main window takes the drag.
            (app.registry.main_window_id.unwrap(), main_pane)
        };
        let lines: Vec<String> = (0..40).map(|index| format!("line {index:02}")).collect();
        let this = Self { app, window, pane };
        {
            let mut parser = this.state().panes[&pane].parser.lock();
            parser.resize(20, 5);
            parser.advance(lines.join("\r\n").as_bytes());
        }
        this
    }

    pub(in crate::app) fn state(&self) -> &crate::app::WindowState {
        &self.app.registry.windows[&self.window]
    }

    pub(in crate::app) fn state_mut(&mut self) -> &mut crate::app::WindowState {
        self.app.registry.windows.get_mut(&self.window).unwrap()
    }

    pub(in crate::app) fn advance(&self, bytes: &[u8]) {
        let pane = &self.state().panes[&self.pane];
        let mut parser = pane.parser.lock();
        parser.advance(bytes);
        pane.__test_publish_input_modes(&parser);
    }

    pub(in crate::app) fn event(&mut self, event: WindowEvent) {
        self.app.do_window_event(None, self.window, event);
    }

    pub(in crate::app) fn move_to(&mut self, x_px: f64, y_px: f64) {
        let position = PhysicalPosition::new(x_px, y_px);
        self.event(WindowEvent::CursorMoved { device_id: DeviceId::dummy(), position });
    }

    pub(in crate::app) fn button(&mut self, button: MouseButton, state: ElementState) {
        self.event(WindowEvent::MouseInput { device_id: DeviceId::dummy(), state, button });
    }

    /// Press the left button at a cell with `modifiers` held.
    pub(in crate::app) fn press(&mut self, row: u16, col: u16, modifiers: ModifiersState) {
        self.state_mut().modifiers = modifiers;
        self.move_to(f64::from(col) * 10.0 + 5.0, f64::from(row) * 20.0 + 10.0);
        self.button(MouseButton::Left, ElementState::Pressed);
    }

    pub(in crate::app) fn release(&mut self) {
        self.button(MouseButton::Left, ElementState::Released);
    }

    /// Drag from one cell to another and let go.
    pub(in crate::app) fn drag(&mut self, from: (u16, u16), to: (u16, u16)) {
        self.press(from.0, from.1, ModifiersState::empty());
        self.move_to(f64::from(to.1) * 10.0 + 5.0, f64::from(to.0) * 20.0 + 10.0);
        self.release();
    }

    pub(in crate::app) fn selection(&self) -> Option<Selection> {
        self.state().selection
    }

    /// The text a copy of the current selection yields; empty with none.
    pub(in crate::app) fn selected_text(&self) -> String {
        let parser = self.state().panes[&self.pane].parser.lock();
        self.selection().map(|selection| selection.as_text(parser.grid())).unwrap_or_default()
    }

    /// The absolute row at the top of the view.
    fn view_top(&self) -> u64 {
        let pane = &self.state().panes[&self.pane];
        let parser = pane.parser.lock();
        pane.resolved_view_top(parser.grid())
    }

    /// Scroll the view back to absolute row `top`.
    fn scroll_to(&mut self, top: u64) {
        let pane_id = self.pane;
        self.state_mut().panes.get_mut(&pane_id).unwrap().pin_viewport_top(Some(top));
    }

    /// When the next scroll step of a held drag is due, if one is.
    fn scroll_due(&self) -> Option<Instant> {
        let due = self.app.frame_due_work_at(Instant::now());
        let step = due.iter().find(|work| work.cause == DueCause::SelectionScroll)?;
        assert_eq!(step.owner, Some(self.window));
        Some(step.deadline)
    }

    /// Run the armed scroll step at its own deadline, as a timer wake does.
    fn step(&mut self) {
        let deadline = self.scroll_due().expect("an armed scroll step");
        self.app.redraw_due = self.app.frame_due_work_at(deadline);
        self.app.service_redraw_due(deadline);
    }
}

/// Held above the pane, a drag scrolls back and keeps selecting without pointer motion, faster the
/// farther out it is, in either window role; back inside, it stops.
#[test]
fn a_drag_held_past_an_edge_scrolls_and_selects_more_than_a_screen() {
    for in_child in [false, true] {
        let mut drag = DragWindow::new(in_child);
        assert_eq!(drag.view_top(), 35);
        drag.press(4, 6, ModifiersState::empty());
        assert_eq!(drag.scroll_due(), None, "inside the pane nothing is armed");
        drag.move_to(5.0, -5.0);
        drag.step();
        assert_eq!(drag.view_top(), 34, "just past the edge is one line a step");
        drag.move_to(5.0, -45.0);
        drag.step();
        drag.step();
        assert_eq!(drag.view_top(), 28, "two cells farther out is three lines a step");
        let selection = drag.selection().unwrap();
        assert_eq!((selection.start, selection.end), ((39, 6), (28, 0)));
        assert!(drag.selected_text().starts_with("line 28\nline 29\n"));
        // The bottom edge scrolls the other way, and following the live tail ends the scroll.
        drag.move_to(195.0, 145.0);
        for expected in [31, 34, 35] {
            drag.step();
            assert_eq!(drag.view_top(), expected);
        }
        drag.step();
        assert_eq!(drag.scroll_due(), None, "nothing is left below the live screen");
        assert_eq!(drag.state().panes[&drag.pane].viewport_top_abs, None, "the view follows again");
        drag.move_to(5.0, -5.0);
        assert!(drag.scroll_due().is_some());
        drag.move_to(5.0, 50.0);
        assert_eq!(drag.scroll_due(), None, "back inside the pane the scroll stops");
    }
}

/// Every way a drag can end also ends its timer, so an idle window never wakes for it.
#[test]
fn the_scroll_stops_when_the_drag_ends() {
    type End = (&'static str, fn(&mut DragWindow));
    let ends: [End; 5] = [
        ("release", |drag| drag.release()),
        ("focus loss", |drag| drag.event(WindowEvent::Focused(false))),
        ("OS drag", |drag| {
            let _ = drag.app.cancel_drag_session();
        }),
        ("program switches screens", |drag| {
            drag.advance(b"\x1b[?1049h");
            drag.step();
        }),
        ("history top", |drag| {
            drag.scroll_to(0);
            drag.step();
        }),
    ];
    for in_child in [false, true] {
        for (name, end) in &ends {
            let mut drag = DragWindow::new(in_child);
            drag.press(2, 6, ModifiersState::empty());
            drag.move_to(5.0, -5.0);
            assert!(drag.scroll_due().is_some(), "{name}: armed");
            end(&mut drag);
            assert_eq!(drag.scroll_due(), None, "{name}, child {in_child}");
        }
    }
}

/// A tab switched away takes its drag along: the armed step finds the gesture gone and arms nothing.
#[test]
fn the_scroll_stops_when_its_tab_is_left() {
    let mut drag = DragWindow::new(false);
    drag.app.__test_seed_tab("other");
    drag.app.__test_invoke_activate_main_tab(0);
    drag.press(2, 6, ModifiersState::empty());
    drag.move_to(5.0, -5.0);
    assert!(drag.scroll_due().is_some());
    drag.app.__test_invoke_activate_main_tab(1);
    if drag.scroll_due().is_some() {
        drag.step();
    }
    assert_eq!(drag.scroll_due(), None);
    assert_eq!(drag.view_top(), 35, "the left pane did not scroll");
}

/// The pointer leaving the window reports no position, so the drag goes on where it last was.
#[test]
fn the_scroll_survives_the_pointer_leaving_the_window() {
    let mut drag = DragWindow::new(true);
    drag.scroll_to(10);
    drag.press(2, 6, ModifiersState::empty());
    drag.move_to(5.0, 105.0);
    drag.event(WindowEvent::CursorLeft { device_id: DeviceId::dummy() });
    drag.step();
    assert_eq!(drag.view_top(), 11, "a drag past the bottom still goes down");
}

/// The alternate screen has no history, and a program that tracks the mouse owns its drag.
#[test]
fn no_scroll_is_armed_without_local_history() {
    let mut drag = DragWindow::new(false);
    drag.advance(b"\x1b[?1049h");
    drag.press(2, 6, ModifiersState::empty());
    drag.move_to(5.0, -5.0);
    assert_eq!(drag.scroll_due(), None, "alternate screen");
    let mut drag = DragWindow::new(false);
    drag.advance(b"\x1b[?1002h\x1b[?1006h");
    drag.press(2, 6, ModifiersState::empty());
    drag.move_to(5.0, -5.0);
    assert_eq!(drag.scroll_due(), None, "tracked mouse");
    drag.release();
    drag.press(2, 6, ModifiersState::SHIFT);
    drag.move_to(5.0, -5.0);
    assert!(drag.scroll_due().is_some(), "Shift claims the drag from the program");
}

/// The first step is one interval after the pointer passed the edge, and shaking the pointer there
/// neither hurries nor delays it, so the scroll has one speed for one distance.
#[test]
fn motion_does_not_move_an_armed_step() {
    let mut drag = DragWindow::new(false);
    drag.press(2, 6, ModifiersState::empty());
    let before = Instant::now();
    drag.move_to(5.0, -5.0);
    let due = drag.scroll_due().expect("an armed scroll step");
    assert!((before + STEP_INTERVAL..=Instant::now() + STEP_INTERVAL).contains(&due));
    drag.move_to(15.0, -45.0);
    assert_eq!(drag.scroll_due(), Some(due));
}

/// A hidden window keeps no wake, and an absurd distance is still a bounded step.
#[test]
fn a_step_is_bounded_and_a_hidden_window_arms_no_wake() {
    let mut drag = DragWindow::new(false);
    drag.press(4, 6, ModifiersState::empty());
    drag.move_to(5.0, -1.0e9);
    drag.step();
    assert_eq!(drag.view_top(), 35 - u64::from(MAX_STEP_LINES.unsigned_abs()));
    drag.state_mut().hidden = true;
    assert_eq!(drag.scroll_due(), None);
}

/// Shift+click moves the free end of the selection and keeps its anchor, scrolled or not; the drag
/// that follows goes on from there. A click without Shift starts over.
#[test]
fn shift_click_extends_the_selection() {
    for in_child in [false, true] {
        let mut drag = DragWindow::new(in_child);
        drag.drag((1, 5), (1, 6));
        assert_eq!(drag.selected_text(), "36");
        drag.press(3, 6, ModifiersState::SHIFT);
        assert_eq!(drag.selected_text(), "36\nline 37\nline 38");
        drag.move_to(65.0, 50.0);
        assert_eq!(drag.selected_text(), "36\nline 37", "the held click goes on as a drag");
        drag.release();
        // Scrolled back, the click names a row above the anchor.
        drag.scroll_to(30);
        drag.press(0, 0, ModifiersState::SHIFT);
        drag.release();
        let selection = drag.selection().unwrap();
        assert_eq!((selection.start, selection.end), ((36, 5), (30, 0)));
        drag.press(0, 0, ModifiersState::empty());
        drag.release();
        assert_eq!(drag.selection(), None, "a plain click still clears");
    }
}

/// Extending a word selection keeps whole words and the word it started from.
#[test]
fn shift_click_extends_by_the_selections_own_unit() {
    let mut drag = DragWindow::new(false);
    for _ in 0..2 {
        drag.press(1, 1, ModifiersState::empty());
        drag.release();
    }
    assert_eq!(drag.selected_text(), "line");
    drag.press(2, 6, ModifiersState::SHIFT);
    drag.release();
    assert_eq!(drag.selected_text(), "line 36\nline 37");
    drag.press(0, 5, ModifiersState::SHIFT);
    drag.release();
    assert_eq!(drag.selected_text(), "35\nline", "the first word stays inside");
}

/// A program that tracks the mouse clears a selection only with its own clicks, so there Shift
/// starts a new selection instead of extending one it could not otherwise replace.
#[test]
fn shift_starts_over_while_a_program_tracks_the_mouse() {
    let mut drag = DragWindow::new(false);
    drag.drag((1, 0), (1, 3));
    drag.advance(b"\x1b[?1000h\x1b[?1006h");
    drag.press(2, 5, ModifiersState::SHIFT);
    drag.move_to(65.0, 50.0);
    drag.release();
    assert_eq!(drag.selected_text(), "37");
}

/// Text replaced under the selection leaves nothing to extend.
#[test]
fn shift_click_starts_over_when_the_selected_text_changed() {
    let mut drag = DragWindow::new(false);
    drag.drag((1, 0), (1, 3));
    drag.advance(b"\x1b[2;1HXXXX");
    drag.press(3, 5, ModifiersState::SHIFT);
    let selection = drag.selection().unwrap();
    assert_eq!((selection.start, selection.end), ((38, 5), (38, 5)));
}

/// Alt+drag selects a block, a drag past the edge extends it, and Alt+Shift+click turns an
/// existing selection into one.
#[test]
fn alt_drag_selects_a_block() {
    for in_child in [false, true] {
        let mut drag = DragWindow::new(in_child);
        drag.press(1, 5, ModifiersState::ALT);
        drag.move_to(65.0, 70.0);
        assert_eq!(drag.selected_text(), "36\n37\n38");
        assert!(drag.selection().unwrap().block);
        drag.release();
        drag.press(4, 5, ModifiersState::SHIFT);
        drag.release();
        assert_eq!(drag.selected_text(), "3\n3\n3\n3", "Shift keeps the block's shape");
        drag.drag((1, 0), (2, 3));
        drag.press(3, 1, ModifiersState::ALT | ModifiersState::SHIFT);
        drag.release();
        assert_eq!(drag.selected_text(), "li\nli\nli");
        drag.press(2, 2, ModifiersState::ALT);
        drag.release();
        assert_eq!(drag.selection(), None, "an Alt+click alone selects nothing");
    }
}
