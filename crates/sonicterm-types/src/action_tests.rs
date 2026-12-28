use super::*;

/// A bound snippet can hold a secret, and actions are written to debug logs, so the text's debug
/// form names only its length, alone and inside its action.
#[test]
fn typed_text_debug_output_never_shows_the_text() {
    let action = Action::SendText(TypedText("hunter2\n".into()));
    let printed = format!("{action:?} {action:#?}");
    assert!(!printed.contains("hunter2"), "{printed}");
    assert!(printed.contains("8 bytes"), "{printed}");
}
