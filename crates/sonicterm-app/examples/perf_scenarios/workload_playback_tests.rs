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
        let mut pauses = 0;
        play(scratch.path(), variant, &mut out, |duration| {
            assert_eq!(duration, Duration::from_millis(16));
            pauses += 1;
            assert_eq!(*flushed.borrow(), ends[..pauses]);
        })
        .unwrap();
        assert_eq!(pauses, 300);
        assert_eq!(*flushed.borrow(), ends);
        assert!(out.bytes == expected, "{variant} bytes differ");
    }
}

/// A damaged or missing second frame cannot emit a prefix or receive a pause of its own.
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
        let mut pauses = 0;
        assert!(play(scratch.path(), "sync", &mut out, |_| pauses += 1).is_err());
        assert_eq!((out.bytes.len(), pauses), (frames[0].byte_len(), 1));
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
        assert!(
            play(scratch.path(), "default", &mut bytes, |_| panic!("unexpected pause")).is_err()
        );
        assert!(bytes.is_empty());
    }
}

/// An invalid selector, wrong frame kind, failed write or failed flush stops before sleeping.
#[test]
fn playback_rejects_bad_selectors_and_output_errors() {
    let scratch = tempfile::tempdir().unwrap();
    let frames = fixtures(&crate::scenarios::plan("S10", "default", true).unwrap());
    frames[0].write_under(&scratch.path().join("workload/fixtures")).unwrap();
    let no_pause = |_| panic!("failed frame cannot be paced");
    for variant in ["", "other", "sync"] {
        let mut bytes = Vec::new();
        assert!(play(scratch.path(), variant, &mut bytes, no_pause).is_err());
        assert!(bytes.is_empty());
    }
    let mut full = &mut [][..];
    assert!(play(scratch.path(), "default", &mut full, no_pause).is_err());
    let mut failing = Capture { fail_flush: true, ..Capture::default() };
    assert!(play(scratch.path(), "default", &mut failing, no_pause).is_err());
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
