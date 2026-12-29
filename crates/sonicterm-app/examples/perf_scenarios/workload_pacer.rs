//! S10's sender: it starts each frame on a fixed schedule, and records when each one really went out.
//!
//! The rate a scenario shows can only be judged beside the rate that was sent, so the record says how much of a
//! slow stream was the sender's own sleep and how much was output that the terminal had not taken yet.

use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// The planned time from the start of one frame to that of the next. It is longer than a 60 Hz refresh, so that a
/// display and the Windows console, which both paint at that rate, can show every frame.
pub(super) const FRAME_INTERVAL: Duration = Duration::from_millis(20);
/// The record's place under the run's scratch directory.
const RECORD: &str = "workload/sent-frames.json";

/// The time source of a sender, which a test replaces.
pub(super) trait PaceClock {
    /// Time since any fixed moment.
    fn now(&self) -> Duration;
    /// Sleep for `duration`; an error ends the stream.
    fn sleep(&mut self, duration: Duration) -> io::Result<()>;
}

/// Time since the process first asked, on a clock that nothing sets back.
pub(super) fn monotonic() -> Duration {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed()
}

/// What a sender did, as the `stream` phase of `result.json` repeats it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SentFrames {
    /// Frames written.
    pub(crate) frames: u32,
    /// Frames a second between the starts of the first and the last one.
    pub(crate) rate_fps: f64,
    /// Frames that started a whole interval or more behind their plan, each of which moved the plan.
    pub(crate) late_frames: u32,
    /// Time spent in writes, where a full terminal holds the sender back.
    pub(crate) write_ms: f64,
    /// Time by which sleeps lasted longer than asked.
    pub(crate) oversleep_ms: f64,
}

/// Write each of `frames` at its planned moment and wait out the last interval.
///
/// A frame builds on those before it, so none is left out. One that is an interval or more behind moves the
/// plan of the rest instead of being followed by a burst without pauses.
pub(super) fn send_frames(
    frames: &[impl AsRef<[u8]>],
    out: &mut impl Write,
    clock: &mut impl PaceClock,
) -> io::Result<SentFrames> {
    let mut sent = SentFrames::default();
    let first_start = clock.now();
    let (mut planned, mut last_start) = (first_start, first_start);
    for frame in frames {
        let start = wait_until(planned, clock, &mut sent)?;
        if start >= planned + FRAME_INTERVAL {
            sent.late_frames += 1;
            planned = start;
        }
        last_start = start;
        out.write_all(frame.as_ref())?;
        out.flush()?;
        sent.write_ms += clock.now().saturating_sub(start).as_secs_f64() * 1e3;
        sent.frames += 1;
        planned += FRAME_INTERVAL;
    }
    wait_until(planned, clock, &mut sent)?;
    let span_s = last_start.saturating_sub(first_start).as_secs_f64();
    if span_s > 0.0 {
        sent.rate_fps = f64::from(sent.frames - 1) / span_s;
    }
    Ok(sent)
}

/// Sleep until `planned` unless it has passed, and return the time then.
fn wait_until(
    planned: Duration,
    clock: &mut impl PaceClock,
    sent: &mut SentFrames,
) -> io::Result<Duration> {
    let now = clock.now();
    if now >= planned {
        return Ok(now);
    }
    clock.sleep(planned - now)?;
    let woken = clock.now();
    sent.oversleep_ms += woken.saturating_sub(planned).as_secs_f64() * 1e3;
    Ok(woken)
}

/// Keep `sent` for the harness, which reads it once the stream has ended.
pub(super) fn save(scratch: &Path, sent: &SentFrames) -> io::Result<()> {
    std::fs::write(scratch.join(RECORD), serde_json::to_vec(sent)?)
}

/// The record of a sender that has finished; `None` for a stream that a shell loop played.
pub(crate) fn saved(scratch: &Path) -> Option<SentFrames> {
    serde_json::from_slice(&std::fs::read(scratch.join(RECORD)).ok()?).ok()
}

#[cfg(test)]
#[path = "workload_pacer_tests.rs"]
mod workload_pacer_tests;
