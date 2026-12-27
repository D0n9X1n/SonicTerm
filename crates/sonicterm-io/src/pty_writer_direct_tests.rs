//! The writer thread and replies that skip it share one input without splitting or losing any.
use super::*;
use crate::pty::pty_test_support::*;

struct SharedInput(Arc<Mutex<Vec<u8>>>);

impl Write for SharedInput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The rest of a reply the input took in part is written even when the spool has failed since, and
/// before anything else. Without it the program would wait for the reply's last byte forever.
#[test]
fn the_end_of_a_reply_outlives_a_failed_spool() {
    #[cfg(windows)]
    let _live_pty_guard = lock_live_pty_test();
    for failed in [true, false] {
        let input = Arc::new(Mutex::new(Vec::new()));
        let (ui, rx) = diagnostic_input_channel();
        let (replies, reader) = reply_spool();
        let direct = Arc::clone(&input);
        let write_now = move |bytes: &[u8]| {
            direct.lock().extend_from_slice(&bytes[..2]);
            Ok(2)
        };
        reader.set_write_now(
            Box::new(write_now),
            ui.queued_bytes.clone(),
            ui.writer_progress.clone(),
        );
        replies.send(b"\x1b[24;80R".to_vec()).unwrap();
        if failed {
            reader.fail(std::io::Error::other("no space for the spill"));
        } else {
            replies.send(b"\x1b[0n".to_vec()).unwrap();
        }
        let (cancel_tx, cancel_rx) = crossbeam_channel::bounded(1);
        let mut writer = spawn_writer_thread(
            Box::new(SharedInput(input.clone())),
            rx,
            cancel_rx,
            ui.queued_bytes.clone(),
            ui.writer_progress.clone(),
            reader,
        );
        let messages = if failed { 1 } else { 2 };
        observe_until(&ui, |diagnostics| diagnostics.completed_messages == messages);
        let expected: &[u8] = if failed { b"\x1b[24;80R" } else { b"\x1b[24;80R\x1b[0n" };
        assert_eq!(*input.lock(), expected, "failed {failed}");
        // Input still reaches the program after its replies failed.
        ui.send(b"key".to_vec()).unwrap();
        observe_until(&ui, |diagnostics| diagnostics.completed_messages == messages + 1);
        assert!(input.lock().ends_with(b"key"));
        cancel_tx.send(()).unwrap();
        writer.finish("the shared input writer");
    }
}

/// Replies sent from one thread while keys arrive from another stay whole and in order, however
/// they reach the input, and every key arrives.
#[test]
fn replies_and_keys_from_two_threads_stay_whole() {
    #[cfg(windows)]
    let _live_pty_guard = lock_live_pty_test();
    const COUNT: usize = 2000;
    let input = Arc::new(Mutex::new(Vec::new()));
    let (ui, rx) = diagnostic_input_channel();
    let (replies, reader) = reply_spool();
    let direct = Arc::clone(&input);
    let mut calls = 0usize;
    let write_now = move |bytes: &[u8]| {
        // Room for nothing, a part or all of it, in turn.
        calls += 1;
        let taken = [bytes.len(), 0, bytes.len() / 2][calls % 3];
        direct.lock().extend_from_slice(&bytes[..taken]);
        Ok(taken)
    };
    reader.set_write_now(Box::new(write_now), ui.queued_bytes.clone(), ui.writer_progress.clone());
    let (cancel_tx, cancel_rx) = crossbeam_channel::bounded(1);
    let mut writer = spawn_writer_thread(
        Box::new(SharedInput(input.clone())),
        rx,
        cancel_rx,
        ui.queued_bytes.clone(),
        ui.writer_progress.clone(),
        reader,
    );
    let sending = std::thread::spawn(move || {
        for index in 0..COUNT {
            replies.send(format!("<{index}>").into_bytes()).unwrap();
        }
    });
    let mut keys = 0;
    while !sending.is_finished() {
        keys += usize::from(ui.send(b"k".to_vec()).is_ok());
    }
    sending.join().unwrap();
    let expected: String = (0..COUNT).map(|index| format!("<{index}>")).collect();
    let deadline = Instant::now() + Duration::from_secs(10);
    while input.lock().len() < expected.len() + keys && Instant::now() < deadline {
        std::thread::yield_now();
    }
    let written = String::from_utf8(input.lock().clone()).unwrap();
    assert_eq!(written.matches('k').count(), keys);
    assert_eq!(written.replace('k', ""), expected);
    assert!(!written.split('>').any(|part| part.trim_start_matches('k').contains('k')));
    cancel_tx.send(()).unwrap();
    writer.finish("the shared input writer");
}
