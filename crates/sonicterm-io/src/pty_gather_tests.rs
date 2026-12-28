//! The gathering reader and the waiting writer, over scripted reads and over real PTYs.
//!
//! Every wait here is a bound on a hang, never a measure of speed.
use super::*;
use crate::pty::{PtyHandle, PtySize};
use portable_pty::MasterPty;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Long enough that only a hang reaches it, on any runner.
const HANG_LIMIT: Duration = Duration::from_secs(60);

/// One scripted answer to a native read.
#[derive(Clone, Copy)]
enum Step {
    /// This many bytes are ready.
    Ready(usize),
    /// Nothing is ready.
    Empty,
    /// The end of input.
    End,
    /// The read fails with this error number.
    Fail(i32),
}

/// Plays `steps` one native read at a time, then has nothing ready, and counts the reads. Its
/// descriptor always polls ready, so a wait returns at once and only the script decides.
struct Scripted {
    steps: std::vec::IntoIter<Step>,
    next_byte: u8,
    reads: usize,
    ready: UnixStream,
    _peer: UnixStream,
}

impl Scripted {
    fn reader(steps: &[Step]) -> GatherReader<Self> {
        let (ready, mut peer) = UnixStream::pair().expect("a socket pair");
        peer.write_all(b"!").expect("make the descriptor readable");
        let steps = steps.to_vec();
        GatherReader {
            source: Self { steps: steps.into_iter(), next_byte: 0, reads: 0, ready, _peer: peer },
            arrival: None,
        }
    }
}

impl AsRawFd for Scripted {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.ready.as_raw_fd()
    }
}

impl Read for Scripted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        match self.steps.next().unwrap_or(Step::Empty) {
            Step::Ready(count) => {
                assert!(count <= buf.len(), "the script offers more than the reader asked for");
                for byte in &mut buf[..count] {
                    *byte = self.next_byte;
                    self.next_byte = self.next_byte.wrapping_add(1);
                }
                Ok(count)
            }
            Step::Empty => Err(io::ErrorKind::WouldBlock.into()),
            Step::End => Ok(0),
            Step::Fail(code) => Err(io::Error::from_raw_os_error(code)),
        }
    }
}

/// Whether `bytes` continue the scripted sequence from `first`.
fn in_sequence(bytes: &[u8], first: u8) -> bool {
    bytes.iter().enumerate().all(|(index, byte)| *byte == first.wrapping_add(index as u8))
}

/// A short read is a program that paused, such as an echo or a query's answer: it is handed on
/// without asking the terminal for more, even when more would follow.
#[test]
fn a_short_read_is_returned_without_another_read() {
    let mut reader = Scripted::reader(&[Step::Ready(5), Step::Ready(FULL_READ_BYTES)]);
    let mut buf = vec![0; MAX_GATHER_BYTES];
    assert_eq!(reader.read(&mut buf).unwrap(), 5);
    assert_eq!(reader.source.reads, 1);
    // The same after full reads: the short one ends the chunk.
    let mut reader =
        Scripted::reader(&[Step::Ready(1024), Step::Ready(1024), Step::Ready(7), Step::Ready(9)]);
    assert_eq!(reader.read(&mut buf).unwrap(), 2055);
    assert_eq!(reader.source.reads, 3);
    assert!(in_sequence(&buf[..2055], 0));
}

/// Output that ends exactly on a full read looks like a flood, so the reader asks again a bounded
/// number of times and then hands it on; it never waits for bytes that may not come.
#[test]
fn output_ending_on_a_full_read_is_returned_once_the_stream_is_quiet() {
    let mut reader = Scripted::reader(&[Step::Ready(FULL_READ_BYTES)]);
    let mut buf = vec![0; MAX_GATHER_BYTES];
    assert_eq!(reader.read(&mut buf).unwrap(), FULL_READ_BYTES);
    assert_eq!(reader.source.reads, 1 + MAX_EMPTY_READS + 1);
    assert!(in_sequence(&buf[..FULL_READ_BYTES], 0));
}

/// A chunk is as old as its newest byte, not as the reads that found nothing after it. A key pressed
/// during those must stay later than output the program had already printed, and output read after
/// the key later than the key.
#[test]
fn a_chunk_carries_the_time_of_its_last_byte() {
    /// A source whose every native read is timed, so a key press can fall between two of them.
    struct Timed {
        script: Scripted,
        reads_at: Arc<parking_lot::Mutex<Vec<(bool, Instant)>>>,
    }
    impl AsRawFd for Timed {
        fn as_raw_fd(&self) -> std::os::fd::RawFd {
            self.script.as_raw_fd()
        }
    }
    impl Read for Timed {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let result = self.script.read(buf);
            self.reads_at.lock().push((result.is_ok(), Instant::now()));
            // Each read ends at a later instant than the one before it, on any clock.
            std::thread::sleep(Duration::from_micros(100));
            result
        }
    }
    for steps in [
        vec![Step::Ready(FULL_READ_BYTES)],
        vec![Step::Ready(FULL_READ_BYTES), Step::Empty, Step::Empty, Step::Ready(FULL_READ_BYTES)],
    ] {
        let reads_at = Arc::<parking_lot::Mutex<Vec<(bool, Instant)>>>::default();
        let arrival = ArrivalTime::default();
        let mut reader = GatherReader {
            source: Timed { script: Scripted::reader(&steps).source, reads_at: reads_at.clone() },
            arrival: Some(arrival.clone()),
        };
        assert!(reader.read(&mut vec![0; MAX_GATHER_BYTES]).unwrap() > 0);
        let arrived_at = arrival.lock().expect("the chunk's time");
        let reads_at = reads_at.lock();
        let last_byte = reads_at.iter().rposition(|(found, _)| *found).unwrap();
        assert!(arrived_at >= reads_at[last_byte].1);
        // The next read can end within the same tick of the clock.
        assert!(arrived_at <= reads_at[last_byte + 1].1, "an empty read made the chunk newer");
    }
}

/// A flood whose writer lags behind the reader by a few empty reads is still one chunk, and the
/// gap count starts again after every read that found bytes.
#[test]
fn a_flood_is_gathered_across_short_gaps_up_to_the_chunk_limit() {
    let gap = [Step::Empty; MAX_EMPTY_READS];
    let steps: Vec<Step> =
        (0..80).flat_map(|_| gap.into_iter().chain([Step::Ready(FULL_READ_BYTES)])).collect();
    let mut reader = Scripted::reader(&steps);
    let mut buf = vec![0; 2 * MAX_GATHER_BYTES];
    assert_eq!(reader.read(&mut buf).unwrap(), MAX_GATHER_BYTES);
    assert!(in_sequence(&buf[..MAX_GATHER_BYTES], 0));
    let rest = 80 * FULL_READ_BYTES - MAX_GATHER_BYTES;
    assert_eq!(reader.read(&mut buf).unwrap(), rest);
    assert!(in_sequence(&buf[..rest], (MAX_GATHER_BYTES % 256) as u8));
}

/// A caller's smaller buffer is filled and never overrun, and an empty one reads nothing.
#[test]
fn the_callers_buffer_bounds_a_chunk() {
    let mut reader = Scripted::reader(&[Step::Ready(1024), Step::Ready(476), Step::Ready(1)]);
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    assert_eq!(reader.source.reads, 0);
    let mut buf = vec![0; 1500];
    assert_eq!(reader.read(&mut buf).unwrap(), 1500);
    assert_eq!(reader.source.reads, 2);
}

/// An end or an error found while gathering never costs the bytes before it: they are returned
/// first, and the next read reports how the stream ended.
#[test]
fn bytes_before_an_end_or_an_error_are_delivered_first() {
    let mut buf = vec![0; MAX_GATHER_BYTES];
    // `EIO` is how Linux reports that the last child-side descriptor closed.
    for (ending, again) in [(Step::End, Step::End), (Step::Fail(libc::EIO), Step::Fail(libc::EIO))]
    {
        let mut reader = Scripted::reader(&[Step::Ready(1024), ending, again]);
        assert_eq!(reader.read(&mut buf).unwrap(), 1024);
        assert_eq!(reader.read(&mut buf).unwrap(), 0);
    }
    let failure = Step::Fail(libc::ENXIO);
    let mut reader = Scripted::reader(&[Step::Ready(1024), failure, failure]);
    assert_eq!(reader.read(&mut buf).unwrap(), 1024);
    assert_eq!(reader.read(&mut buf).unwrap_err().raw_os_error(), Some(libc::ENXIO));
}

/// A signal before any byte is reported, so the reader thread can check for cancellation; one
/// after bytes arrived loses none of them.
#[test]
fn an_interrupted_read_loses_nothing() {
    let signal = Step::Fail(libc::EINTR);
    let mut reader = Scripted::reader(&[signal, Step::Ready(1024), signal, Step::Ready(3)]);
    let mut buf = vec![0; MAX_GATHER_BYTES];
    assert_eq!(reader.read(&mut buf).unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert_eq!(reader.read(&mut buf).unwrap(), 1024);
    assert_eq!(reader.read(&mut buf[1024..]).unwrap(), 3);
    assert!(in_sequence(&buf[..1027], 0));
}

/// A real PTY in raw mode, and its child side as a blocking file.
fn raw_pty() -> (Box<dyn MasterPty + Send>, File) {
    let size = PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 };
    let pair = portable_pty::native_pty_system().openpty(size).expect("open a pty");
    let child_side = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(pair.master.tty_name().expect("the child side's path"))
        .expect("open the child side");
    let mut termios: libc::termios = {
        // SAFETY: `termios` is a plain struct of integers, so all-zero is valid to overwrite.
        unsafe { std::mem::zeroed() }
    };
    let descriptor = child_side.as_raw_fd();
    let status = {
        // SAFETY: `descriptor` is the live `child_side`; `termios` is writable.
        unsafe { libc::tcgetattr(descriptor, &mut termios) }
    };
    assert_eq!(status, 0);
    // SAFETY: `termios` was filled by the successful `tcgetattr`.
    unsafe { libc::cfmakeraw(&mut termios) };
    let status = {
        // SAFETY: `descriptor` is still live and `termios` is initialized.
        unsafe { libc::tcsetattr(descriptor, libc::TCSANOW, &termios) }
    };
    assert_eq!(status, 0);
    (pair.master, child_side)
}

/// A pattern whose period shares no factor with a kernel buffer, so a lost, repeated or moved
/// block changes the bytes.
fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|index| (index % 251) as u8).collect()
}

/// Run `work` on its own thread and deliver its result, so a hang fails instead of blocking.
fn on_thread<Output: Send + 'static>(
    work: impl FnOnce() -> Output + Send + 'static,
) -> Receiver<Output> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver
}

/// The master as the source of a [`GatherReader`], counting its native reads.
struct Counted {
    file: File,
    reads: Arc<AtomicUsize>,
}

impl AsRawFd for Counted {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.file.as_raw_fd()
    }
}

impl Read for Counted {
    // Ordering: `reads` is a SeqCst count the test compares after the read it waits for returned.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.file.read(buf)
    }
}

fn counted_reader(master: &dyn MasterPty) -> (GatherReader<Counted>, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let file = nonblocking_duplicate(master).expect("duplicate the master");
    (GatherReader { source: Counted { file, reads: reads.clone() }, arrival: None }, reads)
}

/// Wait until the reader has asked the terminal once and found nothing.
fn wait_for_first_read(reads: &AtomicUsize) {
    let deadline = std::time::Instant::now() + HANG_LIMIT;
    while reads.load(Ordering::SeqCst) == 0 {
        assert!(std::time::Instant::now() < deadline, "the reader never read");
        std::thread::yield_now();
    }
    // Give a reader that polls instead of sleeping the time to show it.
    std::thread::sleep(Duration::from_millis(50));
}

/// The most native reads a reader that sleeps while idle can need for one wake.
const MAX_READS_PER_WAKE: usize = 4;

/// An idle reader sleeps in the kernel rather than polling, and an echo wakes it and is returned
/// at once with nothing after it.
#[test]
fn an_idle_reader_sleeps_and_returns_a_small_echo() {
    let (master, mut child_side) = raw_pty();
    let (mut reader, reads) = counted_reader(&*master);
    let echo = on_thread(move || {
        let mut buf = vec![0; MAX_GATHER_BYTES];
        let count = reader.read(&mut buf).expect("read the echo");
        buf.truncate(count);
        buf
    });
    wait_for_first_read(&reads);
    child_side.write_all(b"ls").expect("echo two keys");
    assert_eq!(echo.recv_timeout(HANG_LIMIT).expect("the echo was held back"), b"ls");
    let reads = reads.load(Ordering::SeqCst);
    assert!(reads <= MAX_READS_PER_WAKE, "an idle reader polled: {reads} reads");
}

/// Output a stopped terminal (Ctrl+S) holds is neither ready nor lost: the reader sleeps until the
/// terminal starts again.
#[test]
fn a_stopped_terminal_does_not_make_the_reader_poll() {
    let (master, mut child_side) = raw_pty();
    let (mut reader, reads) = counted_reader(&*master);
    let status = {
        // SAFETY: `child_side` is a live terminal descriptor.
        unsafe { libc::tcflow(child_side.as_raw_fd(), libc::TCOOFF) }
    };
    assert_eq!(status, 0);
    let control = child_side.try_clone().expect("duplicate the child side");
    // The write itself may block until the terminal starts, so it has its own thread.
    let written = on_thread(move || child_side.write_all(b"held").map(|()| child_side));
    let held = on_thread(move || {
        let mut buf = vec![0; 64];
        let count = reader.read(&mut buf).expect("read the held output");
        buf.truncate(count);
        buf
    });
    wait_for_first_read(&reads);
    let stopped_reads = reads.load(Ordering::SeqCst);
    assert!(stopped_reads <= MAX_READS_PER_WAKE, "a stopped terminal polled: {stopped_reads}");
    let status = {
        // SAFETY: `control` is a live duplicate of the terminal descriptor.
        unsafe { libc::tcflow(control.as_raw_fd(), libc::TCOON) }
    };
    assert_eq!(status, 0);
    assert_eq!(held.recv_timeout(HANG_LIMIT).expect("the held output never came"), b"held");
    written.recv_timeout(HANG_LIMIT).expect("the write never ended").expect("write");
}

/// Closing the child side wakes a waiting reader, which reports the end of input and keeps
/// reporting it, without polling a descriptor that stays ready for good.
#[test]
fn a_hangup_ends_a_waiting_read_without_polling() {
    let (master, child_side) = raw_pty();
    let (mut reader, reads) = counted_reader(&*master);
    let ends = on_thread(move || {
        let mut buf = [0; 64];
        [reader.read(&mut buf), reader.read(&mut buf)].map(|end| end.expect("an end of input"))
    });
    wait_for_first_read(&reads);
    drop(child_side);
    assert_eq!(ends.recv_timeout(HANG_LIMIT).expect("the hangup never woke the reader"), [0, 0]);
    let reads = reads.load(Ordering::SeqCst);
    assert!(reads <= 2 * MAX_READS_PER_WAKE, "a closed terminal polled: {reads} reads");
}

/// A flood arrives whole and in order, in chunks no longer than the limit, and then ends.
#[test]
fn a_flood_through_a_real_pty_is_delivered_intact() {
    const FLOOD_BYTES: usize = 1024 * 1024;
    let (master, mut child_side) = raw_pty();
    let mut reader = GatherReader::of(&*master, None).expect("a reader");
    let flood = on_thread(move || child_side.write_all(&pattern(FLOOD_BYTES)));
    let output = on_thread(move || {
        let mut output = Vec::new();
        let mut buf = vec![0; 2 * MAX_GATHER_BYTES];
        loop {
            let count = reader.read(&mut buf).expect("read the flood");
            assert!(count <= MAX_GATHER_BYTES, "a {count}-byte chunk");
            if count == 0 {
                return output;
            }
            output.extend_from_slice(&buf[..count]);
        }
    });
    let output = output.recv_timeout(HANG_LIMIT).expect("the flood never ended");
    flood.recv_timeout(HANG_LIMIT).expect("the writer never ended").expect("write the flood");
    assert_eq!(output.len(), FLOOD_BYTES);
    assert!(output == pattern(FLOOD_BYTES), "the flood changed on its way");
}

/// Everything a program printed just before it exited is delivered, then the output ends: output
/// that is short, that ends on a full read, and that is longer than the terminal buffers.
#[test]
fn output_written_just_before_an_exit_is_delivered_before_the_end() {
    for length in [5, 1023, 1024, 1025, 2048, 100_000] {
        let script = format!("head -c {length} /dev/zero | tr '\\0' x");
        let pty = PtyHandle::spawn_with_args("/bin/sh", &["-c".into(), script], 80, 24)
            .expect("spawn a shell");
        let mut output = Vec::new();
        loop {
            match pty.out_rx.recv_timeout(HANG_LIMIT) {
                Ok(chunk) => output.extend_from_slice(&chunk),
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    panic!("no end after {} of {length} bytes", output.len())
                }
            }
        }
        assert_eq!(output.len(), length);
        assert!(output.iter().all(|byte| *byte == b'x'));
    }
}

/// A paste far larger than the terminal's buffer reaches a program that reads slowly whole and in
/// order: a full buffer makes the writer wait, never drop or fail.
#[test]
fn a_large_paste_reaches_a_slow_reader_intact() {
    const PASTE_BYTES: usize = 1024 * 1024;
    let (master, mut child_side) = raw_pty();
    let mut writer = WaitingWriter::of(&*master).expect("a writer");
    let pasted = on_thread(move || writer.write_all(&pattern(PASTE_BYTES)).map(|()| writer));
    let input = on_thread(move || {
        let mut input = Vec::new();
        let mut buf = [0; 509];
        while input.len() < PASTE_BYTES {
            let count = child_side.read(&mut buf).expect("read the paste");
            input.extend_from_slice(&buf[..count]);
            // Let the writer find the buffer full again and again.
            std::thread::yield_now();
        }
        input
    });
    let input = input.recv_timeout(HANG_LIMIT).expect("the paste never finished");
    pasted.recv_timeout(HANG_LIMIT).expect("the writer never ended").expect("write the paste");
    assert_eq!(input.len(), PASTE_BYTES);
    assert!(input == pattern(PASTE_BYTES), "the paste changed on its way");
}

/// Writing to a terminal whose program is gone fails, whether the program left before the write
/// or while the writer waited for room.
#[test]
fn a_write_to_a_closed_peer_ends_instead_of_waiting() {
    for closed_first in [true, false] {
        let (master, child_side) = raw_pty();
        let mut writer = WaitingWriter::of(&*master).expect("a writer");
        let mut child_side = Some(child_side);
        if closed_first {
            drop(child_side.take());
        }
        // More than any terminal buffers, so an open peer that reads nothing makes it wait.
        let written = on_thread(move || writer.write_all(&pattern(1024 * 1024)));
        if let Some(mut child_side) = child_side {
            // One byte read proves the write began before the peer closes.
            child_side.read_exact(&mut [0]).expect("the start of the write");
            drop(child_side);
        }
        let result = written.recv_timeout(HANG_LIMIT).expect("the write waited for a closed peer");
        // Linux accepts and discards what is written to a terminal whose other side closed.
        if cfg!(target_os = "macos") {
            assert!(result.is_err(), "closed_first={closed_first}");
        }
    }
}

/// A write that must not wait takes what a full terminal has room for, then nothing, and works
/// again once the program has read.
#[test]
fn a_write_now_never_waits_for_the_program() {
    let (master, mut child_side) = raw_pty();
    let writer = WaitingWriter::of(&*master).expect("a writer");
    let mut write_now = writer.write_now();
    let filled = on_thread(move || {
        let bytes = pattern(4096);
        let mut total = 0;
        loop {
            match write_now(&bytes).expect("write what fits") {
                0 => return (total, write_now),
                taken => total += taken,
            }
        }
    });
    let (total, mut write_now) = filled.recv_timeout(HANG_LIMIT).expect("a full terminal waited");
    assert!(total > 0);
    child_side.read_exact(&mut vec![0; total]).expect("read all of it");
    assert_eq!(write_now(b"more").expect("room again"), 4);
}
