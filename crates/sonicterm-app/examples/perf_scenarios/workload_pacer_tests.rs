//! The sender's schedule on a clock that only its own sleeps and writes move.

use super::*;
use std::{cell::Cell, rc::Rc};

/// A clock whose sleeps last `oversleep` longer than asked.
struct FakeClock {
    now: Rc<Cell<Duration>>,
    oversleep: Duration,
}

impl PaceClock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }

    fn sleep(&mut self, duration: Duration) -> io::Result<()> {
        self.now.set(self.now.get() + duration + self.oversleep);
        Ok(())
    }
}

/// A terminal that takes `write_time` for each frame, and `stall` more for the frame numbered `stalled`.
struct SlowTerminal {
    now: Rc<Cell<Duration>>,
    write_time: Duration,
    stalled: usize,
    stall: Duration,
    starts: Vec<Duration>,
}

impl Write for SlowTerminal {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.starts.push(self.now.get());
        let stall = if self.starts.len() - 1 == self.stalled { self.stall } else { Duration::ZERO };
        self.now.set(self.now.get() + self.write_time + stall);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Send `count` frames and return the record with the times at which they started.
fn send(count: usize, oversleep_ms: u64, write_ms: u64, stall_ms: u64) -> (SentFrames, Vec<u64>) {
    let now = Rc::new(Cell::new(Duration::from_secs(5)));
    let mut clock = FakeClock { now: now.clone(), oversleep: Duration::from_millis(oversleep_ms) };
    let mut out = SlowTerminal {
        now,
        write_time: Duration::from_millis(write_ms),
        stalled: 3,
        stall: Duration::from_millis(stall_ms),
        starts: Vec::new(),
    };
    let sent = send_frames(&vec![b"frame"; count], &mut out, &mut clock).unwrap();
    let starts = out.starts.iter().map(|start| start.as_millis() as u64 - 5_000).collect();
    (sent, starts)
}

/// Neither the time a write takes nor a sleep that lasts too long adds to the next frame's start.
#[test]
fn writes_and_long_sleeps_do_not_slow_the_rate() {
    let (sent, starts) = send(301, 2, 9, 0);
    assert_eq!(starts[..4], [0, 22, 42, 62], "each sleep ends 2 ms late, and the plan stays");
    assert!((sent.rate_fps - 50.0).abs() < 0.05, "{sent:?}");
    assert_eq!((sent.frames, sent.late_frames), (301, 0));
    assert_eq!((sent.write_ms.round(), sent.oversleep_ms.round()), (2_709.0, 602.0));
}

/// A terminal that held one frame up gets the rest at the usual distance, not in a burst.
#[test]
fn a_stall_moves_the_plan_instead_of_causing_a_burst() {
    let (sent, starts) = send(8, 0, 1, 500);
    assert_eq!(starts, [0, 20, 40, 60, 561, 581, 601, 621]);
    assert_eq!(sent.late_frames, 1);
}

/// A terminal slower than the plan is never outrun, and the record says that the time went into writes.
#[test]
fn a_slow_terminal_sets_the_rate() {
    let (sent, starts) = send(5, 0, 40, 0);
    assert_eq!(starts, [0, 40, 80, 120, 160]);
    assert_eq!((sent.rate_fps, sent.late_frames, sent.write_ms), (25.0, 4, 200.0));
}

/// The harness reads back what the sender saved, and nothing where no sender ran.
#[test]
fn the_record_survives_the_scratch_directory() {
    let scratch = tempfile::tempdir().unwrap();
    std::fs::create_dir(scratch.path().join("workload")).unwrap();
    assert_eq!(saved(scratch.path()), None);
    let sent = send(4, 1, 1, 0).0;
    save(scratch.path(), &sent).unwrap();
    assert_eq!(saved(scratch.path()), Some(sent));
}
