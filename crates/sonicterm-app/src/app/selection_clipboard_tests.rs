use super::*;
use crate::app::{redraw::DueCause, selection_drag::selection_drag_tests::DragWindow};
use winit::{
    event::{ElementState, MouseButton},
    keyboard::ModifiersState,
};

/// A drag window whose host has a primary selection holding `primary`, with the clipboard's own
/// text beside it.
fn with_primary(in_child: bool, primary: &str) -> DragWindow {
    let mut drag = DragWindow::new(in_child);
    drag.app.config.terminal.copy_on_select = true;
    drag.app.testing.test_primary_text = Some(primary.to_owned());
    drag.app.testing.test_clipboard_text = Some("clipboard".to_owned());
    drag
}

fn primary(drag: &DragWindow) -> Option<&str> {
    drag.app.testing.test_primary_text.as_deref()
}

fn clipboard(drag: &DragWindow) -> Option<&str> {
    drag.app.testing.test_clipboard_text.as_deref()
}

/// The input bytes each pane received.
fn written(drag: &DragWindow) -> Vec<(u64, String)> {
    let writes = drag.app.testing.test_pty_writes.lock();
    writes.iter().map(|(pane, bytes)| (*pane, String::from_utf8_lossy(bytes).into())).collect()
}

fn middle_click(drag: &mut DragWindow) {
    drag.button(MouseButton::Middle, ElementState::Pressed);
    drag.button(MouseButton::Middle, ElementState::Released);
}

/// Letting go of a drag, a double-click or a Shift+click puts its text in the primary selection
/// and leaves both the clipboard and the highlight alone.
#[test]
fn a_finished_selection_reaches_the_primary_selection() {
    for in_child in [false, true] {
        let mut drag = with_primary(in_child, "old");
        drag.press(1, 0, ModifiersState::empty());
        drag.move_to(65.0, 30.0);
        assert_eq!(primary(&drag), Some("old"), "a held drag has selected nothing yet");
        drag.release();
        assert_eq!(primary(&drag), Some("line 36"));
        drag.press(2, 6, ModifiersState::SHIFT);
        drag.release();
        assert_eq!(primary(&drag), Some("line 36\nline 37"));
        for _ in 0..2 {
            drag.press(3, 5, ModifiersState::empty());
            drag.release();
        }
        assert_eq!(primary(&drag), Some("38"));
        assert_eq!(clipboard(&drag), Some("clipboard"));
        assert_eq!(drag.selected_text(), "38", "the selection stays");
    }
}

/// A click, a blank selection, a program's own drag and the option being off write nothing.
#[test]
fn nothing_is_copied_without_a_selection_to_copy() {
    let mut drag = with_primary(false, "old");
    drag.press(1, 3, ModifiersState::empty());
    drag.release();
    drag.drag((1, 10), (1, 15));
    assert!(drag.selection().is_some(), "blank cells are selected");
    drag.advance(b"\x1b[?1002h\x1b[?1006h");
    drag.drag((1, 0), (1, 6));
    drag.advance(b"\x1b[?1002l");
    drag.app.config.terminal.copy_on_select = false;
    drag.drag((1, 0), (1, 6));
    assert_eq!(primary(&drag), Some("old"));
    assert_eq!(clipboard(&drag), Some("clipboard"));
}

/// A press that a busy parser refused leaves the old selection, and its release copies nothing.
#[test]
fn a_refused_press_does_not_copy_the_older_selection() {
    let mut drag = with_primary(false, "old");
    drag.drag((1, 0), (1, 6));
    drag.app.testing.test_primary_text = Some("newer".to_owned());
    let parser = std::sync::Arc::clone(&drag.state().panes[&drag.pane].parser);
    let guard = parser.lock();
    drag.press(3, 0, ModifiersState::empty());
    drop(guard);
    drag.release();
    assert!(drag.selection().is_some());
    assert_eq!(primary(&drag), Some("newer"));
}

/// On the alternate screen an explicit copy clears the selection; selecting itself does not.
#[test]
fn copying_on_select_keeps_an_alternate_screen_selection() {
    let mut drag = with_primary(true, "old");
    drag.advance(b"\x1b[?1049h\x1b[Htui text");
    drag.drag((0, 0), (0, 2));
    assert_eq!(primary(&drag), Some("tui"));
    assert_eq!(drag.selected_text(), "tui");
}

/// Hosts without a primary selection use the clipboard, and only when the option is on.
#[cfg(not(target_os = "linux"))]
#[test]
fn without_a_primary_selection_the_option_writes_the_clipboard() {
    let mut drag = DragWindow::new(false);
    drag.app.testing.test_clipboard_text = Some("clipboard".to_owned());
    drag.drag((1, 0), (1, 6));
    assert_eq!(clipboard(&drag), Some("clipboard"), "off by default here");
    drag.app.config.terminal.copy_on_select = true;
    drag.drag((2, 0), (2, 6));
    assert_eq!(clipboard(&drag), Some("line 37"));
    middle_click(&mut drag);
    assert_eq!(written(&drag), [], "and the middle button pastes nothing");
}

/// The middle button pastes the primary selection into the pane under the pointer, which takes the
/// focus, with that pane's own paste protocol.
#[test]
fn the_middle_button_pastes_the_primary_selection() {
    for in_child in [false, true] {
        let mut drag = with_primary(in_child, "echo hi");
        drag.move_to(15.0, 30.0);
        middle_click(&mut drag);
        assert_eq!(written(&drag), [(drag.pane, "echo hi".to_owned())]);
        drag.advance(b"\x1b[?2004h");
        middle_click(&mut drag);
        assert_eq!(written(&drag)[1].1, "\x1b[200~echo hi\x1b[201~");
    }
}

/// A program that tracks the mouse keeps the middle button; Shift takes it back for a paste.
#[test]
fn a_tracking_program_keeps_the_middle_button() {
    let mut drag = with_primary(false, "echo hi");
    drag.advance(b"\x1b[?1000h\x1b[?1006h");
    drag.move_to(15.0, 30.0);
    middle_click(&mut drag);
    let reports: Vec<String> = written(&drag).into_iter().map(|(_, text)| text).collect();
    assert_eq!(reports, ["\x1b[<1;2;2M", "\x1b[<1;2;2m"]);
    drag.state_mut().modifiers = ModifiersState::SHIFT;
    middle_click(&mut drag);
    assert_eq!(written(&drag).last().unwrap().1, "echo hi");
}

/// Nothing is pasted in READONLY, while the left button is held, outside every pane, or for an
/// agent's synthetic click.
#[test]
fn a_middle_click_that_may_not_type_pastes_nothing() {
    type Setup = fn(&mut DragWindow);
    let cases: [(&str, Setup); 5] = [
        ("READONLY", |drag| {
            let state = sonicterm_ui::copy_mode::CopyModeState::read_only_at((0, 0));
            drag.state_mut().set_copy_mode(Some(state));
        }),
        ("left held", |drag| drag.press(1, 1, ModifiersState::empty())),
        ("outside", |drag| drag.move_to(500.0, 500.0)),
        ("agent", |drag| drag.app.interaction.synthesizing_pointer = true),
        ("empty", |drag| drag.app.testing.test_primary_text = Some(String::new())),
    ];
    for (name, setup) in cases {
        let mut drag = with_primary(false, "echo hi");
        drag.move_to(15.0, 30.0);
        setup(&mut drag);
        middle_click(&mut drag);
        assert_eq!(written(&drag), [], "{name}");
    }
}

/// Blank rows and columns hold no text to keep, whatever line breaks join them, so selecting them
/// leaves the last copy alone. An explicit copy of them still copies what is selected.
#[test]
fn a_blank_selection_is_not_copied_on_select() {
    for modifiers in [ModifiersState::empty(), ModifiersState::ALT] {
        let mut drag = with_primary(false, "old");
        drag.advance(b"\x1b[2J");
        drag.press(1, 10, modifiers);
        drag.move_to(155.0, 50.0);
        drag.release();
        assert_eq!(drag.selected_text(), "\n", "two blank rows are selected");
        assert_eq!(primary(&drag), Some("old"), "{modifiers:?}");
        assert_eq!(clipboard(&drag), Some("clipboard"));
        drag.app.copy_selection_for_kind(crate::app::FrontmostKind::Main);
        assert_eq!(clipboard(&drag), Some("\n"), "an explicit copy takes the line break");
    }
}

/// Hold `drag`'s parser on another thread, as the VT worker does while it parses, until the
/// returned sender is dropped; joining the handle then proves it is free.
fn hold_parser(drag: &DragWindow) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<bool>) {
    let parser = std::sync::Arc::clone(&drag.state().panes[&drag.pane].parser);
    let (release, released) = std::sync::mpsc::channel();
    let (held, holding) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let _guard = parser.lock();
        held.send(()).unwrap();
        // The time limit ends a test whose event loop waits for this guard; it returns `true` then.
        released
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_err_and(|error| error == std::sync::mpsc::RecvTimeoutError::Timeout)
    });
    holding.recv().unwrap();
    (release, thread)
}

/// Letting go of the button never waits for a parser that is busy with output.
#[test]
fn a_release_does_not_wait_for_a_busy_parser() {
    for in_child in [false, true] {
        let mut drag = with_primary(in_child, "old");
        drag.press(1, 0, ModifiersState::empty());
        drag.move_to(65.0, 30.0);
        let (release, holder) = hold_parser(&drag);
        drag.release();
        assert_eq!(primary(&drag), Some("old"), "the busy parser has not given the text");
        let due = copy_due(&drag).expect("the copy waits for a later turn");
        turn(&mut drag, due);
        let again = copy_due(&drag).expect("still busy, so it waits again");
        assert!(again > due);
        drop(release);
        assert!(!holder.join().unwrap(), "the event loop waited for the parser");
        turn(&mut drag, again);
        assert_eq!(primary(&drag), Some("line 36"));
        assert_eq!(copy_due(&drag), None, "nothing wakes for a finished copy");
    }
}

/// When the waiting copy is tried next, as the event loop's wait sees it.
fn copy_due(drag: &DragWindow) -> Option<Instant> {
    let due = drag.app.frame_due_work_at(Instant::now());
    due.iter().find(|work| work.cause == DueCause::SelectionCopy).map(|work| work.deadline)
}

/// One event-loop turn at `now`, with what is due by then.
fn turn(drag: &mut DragWindow, now: Instant) {
    drag.app.redraw_due = drag.app.frame_due_work_at(now);
    drag.app.service_redraw_due(now);
}

/// A copy that waited goes only to the selection and pane it was made for: a newer selection,
/// another active pane, replaced text, a closed window or a newer copy each end it, and so does a
/// parser that never comes free.
#[test]
fn a_waiting_copy_ends_when_something_newer_took_its_place() {
    type Change = (&'static str, fn(&mut DragWindow));
    let changes: [Change; 6] = [
        ("another selection, still held", |drag| {
            drag.press(2, 0, ModifiersState::empty());
            drag.move_to(65.0, 50.0);
            assert_eq!(drag.selected_text(), "line 37");
        }),
        ("no selection", |drag| drag.state_mut().set_selection(None)),
        ("another tab", |drag| {
            drag.app.__test_seed_tab("other");
        }),
        ("replaced text", |drag| drag.advance(b"\x1b[2;1HXXXX")),
        ("closed window", |drag| {
            let window = drag.window;
            drag.app.close_child_window(window);
        }),
        ("a parser that stays busy", |drag| {
            let parser = std::sync::Arc::clone(&drag.state().panes[&drag.pane].parser);
            let _guard = parser.lock();
            turn(drag, Instant::now() + RETRY_LIMIT + RETRY_INTERVAL);
        }),
    ];
    for (name, change) in changes {
        let mut drag = with_primary(name == "closed window", "old");
        busy_selection(&mut drag);
        change(&mut drag);
        turn(&mut drag, Instant::now() + RETRY_INTERVAL);
        assert_eq!(primary(&drag), Some("old"), "{name}");
        assert_eq!(copy_due(&drag), None, "{name}: no wake is left");
    }
}

/// Select `line 36` and let go while its parser is busy, then free the parser.
fn busy_selection(drag: &mut DragWindow) {
    drag.press(1, 0, ModifiersState::empty());
    drag.move_to(65.0, 30.0);
    let (release, holder) = hold_parser(drag);
    drag.release();
    drop(release);
    assert!(!holder.join().unwrap());
    assert!(copy_due(drag).is_some());
}

/// Where the option writes the clipboard, a copy the user makes meanwhile is the newer one.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_waiting_copy_never_replaces_a_newer_explicit_one() {
    let mut drag = DragWindow::new(false);
    drag.app.config.terminal.copy_on_select = true;
    drag.app.testing.test_clipboard_text = Some("clipboard".to_owned());
    busy_selection(&mut drag);
    assert!(drag.app.set_clipboard_text("newer".to_owned()));
    turn(&mut drag, Instant::now() + RETRY_INTERVAL);
    assert_eq!(clipboard(&drag), Some("newer"));
}
