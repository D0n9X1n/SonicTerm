//! The one way a test runs its own executable, or a sibling test binary, under a PTY.
//!
//! Dropping a [`PtyHandle`] ends its child. A test binary built for coverage writes its profile
//! as it exits, so a drop that lands while the child is still exiting leaves a truncated profile
//! and the coverage merge fails. [`SelfSpawnedPty`] waits, within a bound, for the child to exit
//! on its own before the PTY is dropped. `self_spawn_tests::every_self_spawn_goes_through_the_helper`
//! fails on any test that hands its own executable to `PtyHandle` outside this type, except the
//! few that end their child on purpose, which it names with their reason.

use std::ops::Deref;
use std::time::{Duration, Instant};

use crate::pty::{
    CommandSpawn, CommandSpawnError, PaneExitStatus, PtyChildExitProbe, PtyHandle, ShellSpawnOpts,
};

/// How long a drop without [`SelfSpawnedPty::finish`] waits for the child to exit.
pub const DROP_EXIT_WAIT: Duration = Duration::from_secs(20);

const POLL: Duration = Duration::from_millis(20);

/// A PTY whose child is a test binary: it derefs to the [`PtyHandle`], and it is dropped only
/// after the child has exited by itself, or after [`DROP_EXIT_WAIT`], when the drop ends the
/// child and fails the test.
pub struct SelfSpawnedPty {
    pty: Option<PtyHandle>,
}

impl SelfSpawnedPty {
    /// [`PtyHandle::spawn_command`], owned by the helper.
    pub fn spawn_command(
        spawn: &CommandSpawn,
        cols: u16,
        rows: u16,
        opts: &ShellSpawnOpts,
    ) -> Result<Self, CommandSpawnError> {
        PtyHandle::spawn_command(spawn, cols, rows, opts).map(|pty| Self { pty: Some(pty) })
    }

    /// [`PtyHandle::spawn_with_args`], owned by the helper.
    pub fn spawn_with_args(
        program: &str,
        args: &[String],
        cols: u16,
        rows: u16,
    ) -> anyhow::Result<Self> {
        PtyHandle::spawn_with_args(program, args, cols, rows).map(|pty| Self { pty: Some(pty) })
    }

    /// Wait up to `within` for the child to exit by itself, draining its output, then drop the
    /// PTY and return how the child ended. Panics, after ending the child, if it is still running.
    pub fn finish(mut self, within: Duration) -> Option<PaneExitStatus> {
        let pty = self.pty.take().expect("a live PTY");
        let probe = pty.child_exit_probe();
        let exited = wait_for_exit(&probe, Some(&pty), within);
        drop(pty);
        assert!(exited, "the self-spawned child did not exit within {within:?}");
        probe.exit_status()
    }

    /// Wait up to `within` for the child to exit by itself, then drop the PTY, which ends a child
    /// still running; returns whether it had exited. For a fixture whose failure path ends the
    /// child on purpose and reports the failure itself.
    pub fn end(mut self, within: Duration) -> bool {
        let pty = self.pty.take().expect("a live PTY");
        let exited = wait_for_exit(&pty.child_exit_probe(), Some(&pty), within);
        drop(pty);
        exited
    }

    /// Give the [`PtyHandle`] to an owner that drops it, such as the app's pane, with the
    /// [`PtyExitWait`] the test must call before that owner goes.
    pub fn hand_over(mut self) -> (PtyHandle, PtyExitWait) {
        let pty = self.pty.take().expect("a live PTY");
        let wait = PtyExitWait { probe: Some(pty.child_exit_probe()) };
        (pty, wait)
    }
}

/// The wait a test owes for a self-spawned PTY it handed to another owner: call
/// [`PtyExitWait::wait`] before that owner drops the PTY. Dropping it unwaited fails the test.
#[must_use = "wait for the child before its PTY's owner drops it"]
pub struct PtyExitWait {
    probe: Option<PtyChildExitProbe>,
}

impl PtyExitWait {
    /// Wait up to `within` for the child to exit by itself; returns whether it did.
    pub fn wait(mut self, within: Duration) -> bool {
        let probe = self.probe.take().expect("an unwaited probe");
        wait_for_exit(&probe, None, within)
    }
}

// Lifecycle: dropping PtyExitWait with its probe still set fails the test; wait takes the probe first.
impl Drop for PtyExitWait {
    fn drop(&mut self) {
        if self.probe.is_some() && !std::thread::panicking() {
            panic!("a handed-over self-spawned PTY was never waited for");
        }
    }
}

impl Deref for SelfSpawnedPty {
    type Target = PtyHandle;

    fn deref(&self) -> &PtyHandle {
        self.pty.as_ref().expect("a live PTY")
    }
}

// Lifecycle: dropping SelfSpawnedPty runs wait_for_exit on its pty, then drops the pty.
impl Drop for SelfSpawnedPty {
    fn drop(&mut self) {
        let Some(pty) = self.pty.take() else {
            // When: `self.pty` is `None`, `finish`, `end` or `hand_over` already took the PTY.
            return;
        };
        let exited = wait_for_exit(&pty.child_exit_probe(), Some(&pty), DROP_EXIT_WAIT);
        drop(pty);
        if !exited && !std::thread::panicking() {
            panic!("the self-spawned child did not exit within {DROP_EXIT_WAIT:?} of the drop");
        }
    }
}

/// Wait up to `within` for the child behind `probe` to exit, draining `pty`'s output meanwhile so
/// the child's last writes never block; returns whether it exited. For a test that hands its
/// self-spawned PTY to the app, which owns the drop: wait on the probe before the app goes.
pub fn wait_for_exit(probe: &PtyChildExitProbe, pty: Option<&PtyHandle>, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if let Some(pty) = pty {
            while pty.out_rx.try_recv().is_ok() {}
        }
        if probe.has_exited().unwrap_or(false) {
            // When: the probe saw the child exit, it finished everything it does at exit.
            return true;
        }
        if Instant::now() >= deadline {
            // When: `Instant::now()` reached `deadline` with the child still running.
            return false;
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
#[path = "self_spawn_tests.rs"]
mod self_spawn_tests;
