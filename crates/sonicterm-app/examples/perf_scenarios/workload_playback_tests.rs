//! Short frame playback keeps the shell's protocol and each fixture's exact boundaries.

use super::*;
use crate::workload::{fixtures, role_script, FixtureBody};
use std::os::unix::fs::symlink;

/// A flush records the bytes delivered so the delay callback can check the boundary immediately.
#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    flushed: std::rc::Rc<std::cell::RefCell<Vec<usize>>>,
    fail_flush: bool,
}

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fail_flush {
            return Err(io::Error::other("fixture flush failed"));
        }
        self.flushed.borrow_mut().push(self.bytes.len());
        Ok(())
    }
}

/// A clock that only the player's own pauses move; each is handed to `paused`.
struct PauseClock<Paused> {
    now: Duration,
    paused: Paused,
}

fn pauses<Paused: FnMut(Duration)>(paused: Paused) -> PauseClock<Paused> {
    PauseClock { now: Duration::ZERO, paused }
}

impl<Paused: FnMut(Duration)> PaceClock for PauseClock<Paused> {
    fn now(&self) -> Duration {
        self.now
    }

    fn sleep(&mut self, duration: Duration) -> io::Result<()> {
        self.now += duration;
        (self.paused)(duration);
        Ok(())
    }
}

/// Only the two short frame plans run one synchronous helper after GO. Shell success owns
/// the sentinel, done file and idle shell, including when the scratch path contains spaces.
#[test]
fn only_short_frames_use_one_foreground_player() {
    for plan in crate::scenarios::all_plans() {
        let script = role_script(&plan, "/tmp/frame test", "nonce");
        let short_frames = plan.short && plan.scenario == "S10";
        assert_eq!(script.matches("s10-player").count(), usize::from(short_frames));
        if !short_frames {
            continue;
        }
        let command = format!(
            "SONICTERM_PERF_S10_PLAYER={} \"$scratch/workload/s10-player\" || exit 1",
            plan.variant
        );
        let (before, after) = script.split_once(&command).unwrap();
        assert!(before.contains("read -r _go"));
        assert!(!before.contains("frames/$frame") && !before.contains("sleep 0.016"));
        assert!(
            after.starts_with("\n    printf 'PERF_DONE 0 nonce\\n'\n    : > \"$scratch/done/0\"")
        );
        assert!(after.contains("exec /bin/zsh -f"));
    }
}

/// Every complete frame must be flushed before exactly one delay, including the last frame.
/// Compare the whole stream to the independently pinned fixture set, not just its length.
#[test]
fn playback_flushes_every_exact_frame_before_its_pause() {
    for variant in ["default", "sync"] {
        let scratch = tempfile::tempdir().unwrap();
        let plan = crate::scenarios::plan("S10", variant, true).unwrap();
        let mut expected = Vec::new();
        let mut ends = Vec::new();
        for fixture in fixtures(&plan) {
            fixture.write_under(&scratch.path().join("workload/fixtures")).unwrap();
            let FixtureBody::Bytes(bytes) = fixture.body else { panic!("frame bytes") };
            expected.extend_from_slice(&bytes);
            ends.push(expected.len());
        }
        let mut out = Capture::default();
        let flushed = out.flushed.clone();
        let mut pause_count = 0;
        let mut clock = pauses(|duration| {
            assert_eq!(duration, FRAME_INTERVAL);
            pause_count += 1;
            assert_eq!(*flushed.borrow(), ends[..pause_count]);
        });
        let sent = play(scratch.path(), variant, &mut out, &mut clock).unwrap();
        assert_eq!(
            (pause_count, sent.frames, sent.late_frames, sent.rate_fps.round()),
            (300, 300, 0, 50.0)
        );
        assert_eq!(*flushed.borrow(), ends);
        assert!(out.bytes == expected, "{variant} bytes differ");
    }
}

/// Every frame is checked before the first is sent, so a damaged or missing one leaves nothing on the screen.
#[test]
fn playback_rejects_incomplete_extra_and_changed_frames() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("workload/fixtures");
    let frames = fixtures(&crate::scenarios::plan("S10", "sync", true).unwrap());
    frames[0].write_under(&root).unwrap();
    let FixtureBody::Bytes(second) = &frames[1].body else { panic!("frame bytes") };
    let mut changed = second.clone();
    changed[0] ^= 1;
    let mut extra = second.clone();
    extra.push(0);
    for content in [None, Some(&second[..second.len() - 1]), Some(&extra[..]), Some(&changed[..])] {
        if let Some(bytes) = content {
            std::fs::write(root.join("frames/1"), bytes).unwrap();
        }
        let mut out = Capture::default();
        let mut no_pause = pauses(|_| panic!("nothing is sent"));
        assert!(play(scratch.path(), "sync", &mut out, &mut no_pause).is_err());
        assert!(out.bytes.is_empty());
    }
}

/// Reject indirect input even when the link points to the correct bytes. A non-regular
/// file must not become an unbounded read or provide a completion signal.
#[test]
fn playback_requires_regular_frame_files() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("workload/fixtures");
    let frames = fixtures(&crate::scenarios::plan("S10", "default", true).unwrap());
    frames[0].write_under(&root).unwrap();
    let first = root.join("frames/0");
    std::fs::rename(&first, root.join("original")).unwrap();
    symlink("../original", &first).unwrap();
    for regular_link in [true, false] {
        if !regular_link {
            std::fs::remove_file(&first).unwrap();
            std::fs::create_dir(&first).unwrap();
        }
        let mut bytes = Vec::new();
        assert!(play(
            scratch.path(),
            "default",
            &mut bytes,
            &mut pauses(|_| panic!("unexpected pause"))
        )
        .is_err());
        assert!(bytes.is_empty());
    }
}

/// An invalid selector, wrong frame kind, failed write or failed flush stops before sleeping.
#[test]
fn playback_rejects_bad_selectors_and_output_errors() {
    let scratch = tempfile::tempdir().unwrap();
    let frames = fixtures(&crate::scenarios::plan("S10", "default", true).unwrap());
    for frame in &frames {
        frame.write_under(&scratch.path().join("workload/fixtures")).unwrap();
    }
    let mut no_pause = pauses(|_| panic!("failed frame cannot be paced"));
    for variant in ["", "other", "sync"] {
        let mut bytes = Vec::new();
        assert!(play(scratch.path(), variant, &mut bytes, &mut no_pause).is_err());
        assert!(bytes.is_empty());
    }
    let mut full = &mut [][..];
    assert!(play(scratch.path(), "default", &mut full, &mut no_pause).is_err());
    let mut failing = Capture { fail_flush: true, ..Capture::default() };
    assert!(play(scratch.path(), "default", &mut failing, &mut no_pause).is_err());
    assert_eq!(failing.bytes.len(), frames[0].byte_len());
}

/// A marker alone cannot select an arbitrary input path. The invocation must name the
/// prepared player's symlink to this executable, even when the temp root has an alias.
#[test]
fn playback_requires_the_bound_scratch_link() {
    let scratch = tempfile::Builder::new().prefix("frame test ").tempdir().unwrap();
    let folder = scratch.path().join("workload");
    std::fs::create_dir(&folder).unwrap();
    let player = folder.join("s10-player");
    let executable = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert!(bound_scratch(&executable).is_err());
    assert!(bound_scratch(Path::new("workload/s10-player")).is_err());
    symlink("/bin/sh", &player).unwrap();
    assert!(bound_scratch(&player).is_err());
    std::fs::remove_file(&player).unwrap();
    let full = crate::scenarios::plan("S10", "sync", false).unwrap();
    install(&full, scratch.path()).unwrap();
    assert!(!player.exists());
    let short = crate::scenarios::plan("S10", "sync", true).unwrap();
    install(&short, scratch.path()).unwrap();
    assert!(install(&short, scratch.path()).is_err(), "never replace an existing link");
    assert_eq!(bound_scratch(&player).unwrap(), scratch.path());
    assert!(bound_scratch(&folder.join("../workload/s10-player")).is_err());
}

/// The sender's thread is on the frame schedule, so macOS does not end its sleeps together with other timers.
/// The kernel is asked, because a refused or misread policy would only show as a slow stream.
#[test]
fn the_sender_declares_its_schedule() {
    let declared = std::thread::spawn(|| {
        wake_on_time().unwrap();
        let mut found = libc::thread_time_constraint_policy {
            period: 0,
            computation: 0,
            constraint: 0,
            preemptible: 0,
        };
        let mut count = libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT;
        let mut is_default = 0;
        let read =
            // SAFETY: the port is this running thread's, and every pointer names a live local of the asked type.
            unsafe {
                libc::thread_policy_get(
                    libc::pthread_mach_thread_np(libc::pthread_self()),
                    libc::THREAD_TIME_CONSTRAINT_POLICY as u32,
                    (&raw mut found).cast(),
                    &mut count,
                    &mut is_default,
                )
            };
        assert_eq!((read, is_default), (0, 0));
        found
    })
    .join()
    .unwrap();
    assert!(declared.computation > 0);
    // The rounding of clock ticks can take one off.
    assert!(declared.period.abs_diff(declared.constraint * 2) <= 1);
}
