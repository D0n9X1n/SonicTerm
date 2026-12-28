use crate::app::selection_drag::selection_drag_tests::DragWindow;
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
