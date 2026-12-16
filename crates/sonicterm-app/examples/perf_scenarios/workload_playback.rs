//! Short macOS S10 playback in the role shell's session.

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
    play(scratch, variant, &mut io::stdout().lock(), std::thread::sleep)
}

/// Check one bounded frame before sending it. Backpressure delays the next frame rather than
/// shortening the pause or making the writer catch up with a burst of unpaced updates.
fn play(
    scratch: &Path,
    variant: &str,
    out: &mut impl Write,
    mut pause: impl FnMut(Duration),
) -> io::Result<()> {
    let plan = crate::scenarios::plan("S10", variant, true)
        .filter(enabled)
        .ok_or_else(|| io::Error::other("unknown S10 player variant"))?;
    let root = scratch.join("workload/fixtures");
    let mut bytes = Vec::new();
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
        bytes.clear();
        file.take(expected.len() as u64 + 1).read_to_end(&mut bytes)?;
        if bytes != expected {
            // When: a frame changed, stop before the role can print a completion sentinel.
            return Err(io::Error::other(format!("invalid S10 frame {}", fixture.relative_path)));
        }
        out.write_all(&bytes)?;
        out.flush()?;
        pause(Duration::from_millis(16));
    }
    Ok(())
}

#[cfg(test)]
#[path = "workload_playback_tests.rs"]
mod workload_playback_tests;
