//! A reply that skips the writer thread: when it may, and that nothing is lost, split or passed.

use super::*;
use crate::pty::SensitiveReply;

/// A spool whose native input takes `room` bytes at once, and what that input received.
struct Fixture {
    sender: PtyReplySender,
    reader: ReplyReader,
    input: Arc<Mutex<Vec<u8>>>,
    room: Arc<AtomicUsize>,
    input_bytes: Arc<AtomicUsize>,
    progress: Arc<crate::pty::PtyWriterProgress>,
}

fn fixture_with(clock: SpoolClock) -> Fixture {
    let (sender, reader) = reply_spool_with(SpillPool::new(u64::MAX), clock);
    let input = Arc::new(Mutex::new(Vec::new()));
    let progress = Arc::new(crate::pty::PtyWriterProgress::new());
    let (room, input_bytes) = (Arc::new(AtomicUsize::new(usize::MAX)), Arc::default());
    let (written, left) = (Arc::clone(&input), Arc::clone(&room));
    reader.set_write_now(
        Box::new(move |bytes| {
            let taken = bytes.len().min(left.load(Ordering::Relaxed));
            written.lock().extend_from_slice(&bytes[..taken]);
            Ok(taken)
        }),
        Arc::clone(&input_bytes),
        Arc::clone(&progress),
    );
    Fixture { sender, reader, input, room, input_bytes, progress }
}

fn fixture() -> Fixture {
    fixture_with(Arc::new(Instant::now))
}

/// With nothing else waiting, the reply reaches the input before the send returns, and the writer
/// thread is not woken for it. An observer sees it once.
#[test]
fn a_reply_with_nothing_ahead_goes_straight_to_the_input() {
    let fixture = fixture();
    fixture.sender.send(b"\x1b[1;1R".to_vec()).unwrap();
    assert_eq!(*fixture.input.lock(), b"\x1b[1;1R");
    assert!(fixture.reader.wake.is_empty());
    assert_eq!(fixture.progress.observe(0, 0).completed_messages, 1);
    assert_eq!(fixture.reader.pop().unwrap(), None);
}

/// Anything the writer owes a turn goes first: an older reply, admitted input, a sensitive reply,
/// or the message it is writing now.
#[test]
fn a_reply_never_passes_what_waits_for_the_writer() {
    type Wait = fn(&Fixture);
    let waits: [(&str, Wait); 4] = [
        ("an older reply", |fixture| {
            fixture.input_bytes.store(1, Ordering::Relaxed);
            fixture.sender.send(b"old".to_vec()).unwrap();
            fixture.input_bytes.store(0, Ordering::Relaxed);
        }),
        ("input", |fixture| fixture.input_bytes.store(1, Ordering::Relaxed)),
        ("the teardown of its pane", |fixture| fixture.progress.close_for_test()),
        ("a sensitive reply", |fixture| {
            let secret = SensitiveReply::new(b"clip".to_vec(), Box::new(()));
            assert!(fixture.reader.sensitive_sender().try_send(secret).is_ok());
        }),
    ];
    for (name, wait) in waits {
        let fixture = fixture();
        wait(&fixture);
        fixture.sender.send(b"new".to_vec()).unwrap();
        assert!(fixture.input.lock().is_empty(), "{name} was passed");
        assert!(fixture.reader.pop().unwrap().unwrap().ends_with(b"new"), "{name}");
    }
    let fixture = fixture();
    let direct = fixture.reader.direct();
    let turn = direct.lock();
    fixture.sender.send(b"new".to_vec()).unwrap();
    drop(turn);
    assert!(fixture.input.lock().is_empty(), "the writer's own message was split");
    assert_eq!(fixture.reader.pop().unwrap().unwrap(), b"new");
}

/// The part of a reply the input had no room for is counted as held, wakes the writer, and keeps
/// later replies behind it.
#[test]
fn the_end_of_a_reply_waits_for_the_writer_and_is_counted() {
    let fixture = fixture();
    fixture.room.store(3, Ordering::Relaxed);
    fixture.sender.send(b"abcdefgh".to_vec()).unwrap();
    assert_eq!(*fixture.input.lock(), b"abc");
    assert_eq!(fixture.sender.stats().resident_bytes, 5);
    assert_eq!(fixture.reader.wake.len(), 1);
    assert_eq!(fixture.progress.observe(0, 0).completed_messages, 0, "it is not written yet");
    fixture.room.store(usize::MAX, Ordering::Relaxed);
    fixture.sender.send(b"next".to_vec()).unwrap();
    assert_eq!(*fixture.input.lock(), b"abc", "a later reply would land inside this one");
    let direct = fixture.reader.direct();
    assert_eq!(fixture.reader.take_rest(&mut direct.lock()), b"defgh");
    assert_eq!(fixture.reader.pop().unwrap().unwrap(), b"next");
    // The spool's own buffer stays allocated, and nothing of the reply is counted any more.
    assert_eq!(fixture.sender.stats().resident_bytes % 1024, 0);
}

/// An input that takes nothing or fails leaves the whole reply to the writer thread, which waits or
/// reports the failure.
#[test]
fn an_input_without_room_leaves_the_reply_whole() {
    for fails in [false, true] {
        let (sender, reader) = reply_spool();
        let write_now: WriteNow =
            Box::new(move |_| if fails { Err(io::ErrorKind::BrokenPipe.into()) } else { Ok(0) });
        let progress = Arc::new(crate::pty::PtyWriterProgress::new());
        reader.set_write_now(write_now, Arc::default(), progress);
        sender.send(b"whole".to_vec()).unwrap();
        assert_eq!(sender.stats().resident_bytes, RAM_BYTES as u64);
        assert_eq!(reader.pop().unwrap().unwrap(), b"whole");
    }
}

/// A pane that closed while a send waited for the spool refuses the reply, as it refuses a queued
/// one: a program being ended gets no more input. The injected clock marks when the send waits.
#[test]
fn a_reply_that_waited_through_the_close_is_refused() {
    let (waits, waiting) = crossbeam_channel::unbounded();
    let fixture = fixture_with(Arc::new(move || {
        let _ = waits.send(());
        Instant::now()
    }));
    let state = fixture.sender.state.lock();
    let sender = fixture.sender.clone();
    let sending = std::thread::spawn(move || sender.send(b"late".to_vec()));
    waiting.recv_timeout(Duration::from_secs(10)).expect("the send waits for the spool");
    fixture.sender.close();
    drop(state);
    let result = sending.join().unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert!(fixture.input.lock().is_empty());
}

/// The native input is released with the writer's reader, though senders live on.
#[test]
fn a_finished_writer_releases_the_input() {
    let Fixture { sender, reader, input, .. } = fixture();
    let held = Arc::strong_count(&input);
    drop(reader);
    assert_eq!(Arc::strong_count(&input), held - 1);
    assert!(sender.send(b"late".to_vec()).is_err());
    assert!(input.lock().is_empty());
}
