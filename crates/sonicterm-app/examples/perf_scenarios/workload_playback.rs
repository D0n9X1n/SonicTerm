//! Short macOS S10 playback in the role shell's session.

use super::pacer::{monotonic, save, send_frames, PaceClock, SentFrames, FRAME_INTERVAL};
use super::{FixtureBody, Plan, Workload};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{symlink, OpenOptionsExt};
use std::path::{Component, Path};
use std::time::Duration;

pub(crate) const SELECTOR: &str = "SONICTERM_PERF_S10_PLAYER";
const PLAYER: &str = "workload/s10-player";

/// Only the short, single-role redraw streams use one writer for all frame files.
pub(super) fn enabled(plan: &Plan) -> bool {
    plan.scenario == "S10"
        && plan.short
        && matches!(plan.variant, "default" | "sync")
        && matches!(plan.roles.as_slice(), [Workload::Frames { count: 300, synchronized }] if *synchronized == (plan.variant == "sync"))
}

/// Give the generated script a stable path to its own harness, independent of checkout paths.
pub(crate) fn install(plan: &Plan, scratch: &Path) -> io::Result<()> {
    if enabled(plan) {
        symlink(std::env::current_exe()?.canonicalize()?, scratch.join(PLAYER))?;
    }
    Ok(())
}

/// A command-local selector is not sufficient: the shell must have invoked the prepared link.
fn bound_scratch(program: &Path) -> io::Result<&Path> {
    let invalid = || io::Error::other("unbound S10 player");
    let scratch = program.parent().and_then(Path::parent).ok_or_else(invalid)?;
    if !program.is_absolute()
        || !program.ends_with(PLAYER)
        || program.components().any(|part| part == Component::ParentDir)
        || !scratch.canonicalize()?.starts_with(std::env::temp_dir().canonicalize()?)
        || fs::read_link(program)? != std::env::current_exe()?.canonicalize()?
    {
        // When: the link or scratch identity differs, no fixture is eligible for playback.
        return Err(invalid());
    }
    Ok(scratch)
}

/// Play the role's frames without starting logging, a session or a window in the child.
pub(crate) fn run(variant: &str) -> io::Result<()> {
    let program =
        std::env::args_os().next().ok_or_else(|| io::Error::other("missing player path"))?;
    let scratch = bound_scratch(Path::new(&program))?;
    wake_on_time()?;
    let sent = play(scratch, variant, &mut io::stdout().lock(), &mut RealClock)?;
    save(scratch, &sent)
}

/// Have this thread's sleeps end when they should.
///
/// macOS ends the sleeps of ordinary threads together with other timers to save power, which can hold a frame
/// back for several intervals. A thread that has declared its schedule is left out of that.
#[allow(deprecated)] // Reading the clock's unit is no reason for the crate that libc names instead.
fn wake_on_time() -> io::Result<()> {
    let mut timebase = libc::mach_timebase_info { numer: 0, denom: 0 };
    let read =
        // SAFETY: `timebase` is a live value of the type that the call fills in.
        unsafe { libc::mach_timebase_info(&mut timebase) };
    if read != 0 || timebase.numer == 0 {
        return Err(io::Error::other("no time base for the S10 player"));
    }
    let ticks = |duration: Duration| {
        (duration.as_nanos() * u128::from(timebase.denom) / u128::from(timebase.numer)) as u32
    };
    // A frame is one small write. The limit is only when it must be done, which the wait for output may exceed.
    let mut schedule = libc::thread_time_constraint_policy {
        period: ticks(FRAME_INTERVAL),
        computation: ticks(Duration::from_millis(1)),
        constraint: ticks(FRAME_INTERVAL / 2),
        preemptible: 1,
    };
    let set =
        // SAFETY: the port is this running thread's, and the count is that of the structure passed with it.
        unsafe {
            libc::thread_policy_set(
                libc::pthread_mach_thread_np(libc::pthread_self()),
                libc::THREAD_TIME_CONSTRAINT_POLICY as u32,
                (&raw mut schedule).cast(),
                libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT,
            )
        };
    if set != 0 {
        return Err(io::Error::other(format!("no schedule for the S10 player: {set}")));
    }
    Ok(())
}

/// The process's own clock.
struct RealClock;

impl PaceClock for RealClock {
    fn now(&self) -> Duration {
        monotonic()
    }

    fn sleep(&mut self, duration: Duration) -> io::Result<()> {
        std::thread::sleep(duration);
        Ok(())
    }
}

/// Check every bounded frame before the first is sent, so that no file is read while the stream is timed.
fn play(
    scratch: &Path,
    variant: &str,
    out: &mut impl Write,
    clock: &mut impl PaceClock,
) -> io::Result<SentFrames> {
    let plan = crate::scenarios::plan("S10", variant, true)
        .filter(enabled)
        .ok_or_else(|| io::Error::other("unknown S10 player variant"))?;
    let root = scratch.join("workload/fixtures");
    let mut frames = Vec::new();
    for fixture in super::fixtures(&plan) {
        let FixtureBody::Bytes(expected) = fixture.body else {
            return Err(io::Error::other("expected a single S10 frame"));
        };
        // A replaced pipe must not block the role. The extra byte detects an appended payload.
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(root.join(&fixture.relative_path))?;
        if !file.metadata()?.is_file() {
            // When: the fixture is not a regular file, it cannot be a generated frame.
            return Err(io::Error::other("invalid S10 frame file"));
        }
        let mut bytes = Vec::with_capacity(expected.len() + 1);
        file.take(expected.len() as u64 + 1).read_to_end(&mut bytes)?;
        if bytes != expected {
            // When: a frame changed, stop before the role prints any of them.
            return Err(io::Error::other(format!("invalid S10 frame {}", fixture.relative_path)));
        }
        frames.push(bytes);
    }
    send_frames(&frames, out, clock)
}

#[cfg(test)]
#[path = "workload_playback_tests.rs"]
mod workload_playback_tests;
