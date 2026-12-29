//! Encoding allocations and synchronous work at the clipboard broadcast boundary.

use super::*;
use crate::lib_tests::CountAllocations;

#[test]
fn text_paste_allocates_only_the_admitted_buffer() {
    // Measure only encoding: neither caller-owned input nor the transport is part of the buffer.
    for text in [String::new(), "a日🦀".repeat(32768)] {
        let bytes = text.len();
        let payload = UserPayload::Text(text);
        for bracketed in [false, true] {
            let target = PasteTarget { bracketed, dialect: ShellDialect::Unknown };
            let needed = bytes + if bracketed { 12 } else { 0 };
            let counter = CountAllocations::start();
            let encoded = encode_payload(&payload, target, needed).unwrap();
            let work = (counter.count(), counter.peak_bytes());
            drop(counter);
            assert_eq!(work, (u64::from(needed != 0), needed));
            assert_eq!(encoded.len(), needed);
            if needed != 0 {
                let counter = CountAllocations::start();
                let refusal = encode_payload(&payload, target, needed - 1);
                assert_eq!(counter.count(), 0);
                drop(counter);
                assert_eq!(refusal, Err(PasteRefusal::TooLarge { needed }));
            }
        }
    }
}

/// A paste to 32 panes makes one buffer for each encoding they want, not one for each pane, and every pane
/// gets the bytes that its own paste mode and shell ask for. Text is the same for every shell.
#[test]
fn panes_with_the_same_paste_target_share_one_buffer() {
    let shells = [ShellDialect::Posix, ShellDialect::Fish, ShellDialect::PowerShell];
    let text = UserPayload::Text("a line\n".repeat(4096));
    let paths = UserPayload::Paths(vec!["it's here".into()]);
    let refused = UserPayload::Paths(vec!["bell\u{7}".into()]);
    for (payload, distinct) in [(text, 2), (paths, 6), (refused, 0)] {
        let mut encodings = PasteEncodings::default();
        let mut buffers = std::collections::BTreeSet::new();
        for pane in 0..32 {
            let target = PasteTarget { bracketed: pane % 2 == 0, dialect: shells[pane % 3] };
            let shared = encodings.encode(&payload, target);
            let own = encode_payload(&payload, target, MAX_PTY_INPUT_MESSAGE_BYTES);
            assert_eq!(shared.as_deref(), own.as_deref(), "pane {pane}");
            buffers.extend(shared.map(|bytes| bytes.as_ptr() as usize).ok());
        }
        assert_eq!(buffers.len(), distinct);
    }
}

#[cfg(any(windows, unix))]
#[test]
fn real_pty_large_text_paste_admits_only_writable_broadcast_recipients() {
    // The idle PTYs have no VT workers to renegotiate modes. No Enter is sent. Capture successful
    // admissions, not attempts or completed writes, and never read or change the native clipboard.
    use crate::app::{
        mod_tests::{input_test_windows, PtySubmissions},
        pty_test_support::{isolated_with_output, IsolationConfig},
    };
    use sonicterm_cfg::keymap::BroadcastScope;
    use sonicterm_ui::{broadcast::BroadcastState, copy_mode::CopyModeState};

    if isolated_with_output(IsolationConfig::baseline(Duration::from_secs(60))) {
        return;
    }
    let (mut app, [(main, source), (_, receiver), (blocked, _)]) = input_test_windows();
    app.pane_by_id(receiver).unwrap().parser.lock().advance(b"\x1b[?2004h");
    app.registry.windows.get_mut(&blocked).unwrap().copy_mode =
        Some(CopyModeState::read_only_at((0, 0)));
    app.interaction.broadcast =
        BroadcastState::On { scope: BroadcastScope::AllTabs, source_pane: source };
    let text = "a日🦀".repeat(32768);
    app.__test_set_memory_clipboard(&text);
    app.wait_for_input_queues();
    let kind = app.kind_for(main);
    let submitted = PtySubmissions::start();
    // This thread's allocation totals include the observer's snapshot copies. They describe
    // dispatch work, not elapsed time, background writer memory or process-wide retention.
    let counter = CountAllocations::start();
    app.paste_clipboard_for_kind(kind);
    let allocations = counter.count();
    let peak_bytes = counter.peak_bytes();
    drop(counter);
    let admitted = submitted.take();
    assert_eq!(admitted.len(), 2);
    assert_eq!((admitted[0].0, admitted[1].0), (source, receiver));
    assert!(admitted[0].1 == text.as_bytes());
    let guarded = [b"\x1b[200~".as_slice(), text.as_bytes(), b"\x1b[201~"].concat();
    assert!(admitted[1].1 == guarded);
    let admitted_bytes = admitted.iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
    assert_eq!(admitted_bytes, 2 * text.len() + 12);
    println!("broadcast paste: admitted_bytes={admitted_bytes} dispatch_allocations_with_observer={allocations} dispatch_peak_bytes_with_observer={peak_bytes}");
}
