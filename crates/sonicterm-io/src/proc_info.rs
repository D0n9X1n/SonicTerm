//! Foreground-process probe for a pty's controlling shell.
//!
//! Used by the tab-title renderer to pick a Nerd Font icon based on what's
//! actually running in the pane right now (zsh vs nvim vs ssh vs cargo).
//!
//! macOS ranks terminal-facing foreground-group descendants from one native snapshot,
//! falling back to the ordered deepest walk when metadata is unavailable. Windows
//! walks the deepest shell descendant. Other platforms return no foreground-process name.

/// Foreground process identity and privilege presentation state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    /// Normalized executable basename used by tab-title icon matching.
    pub name: String,
    /// Whether this foreground process requires a privilege warning.
    pub privileged: bool,
}

/// A process's identity: its pid plus a start token that changes when the pid is reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessIdentity {
    /// Process id the shell had when it was spawned.
    pub pid: u32,
    /// Platform start token: macOS start time in microseconds, Windows creation `FILETIME`.
    pub start: u64,
}

/// Start token of a live macOS process, or `None` when it cannot be read (gone or restricted).
///
/// A foreground probe reads it before and after walking the process table, so a pid that
/// was reused for another process while the probe ran never yields an observation.
#[cfg(target_os = "macos")]
pub fn process_start_token(pid: u32) -> Option<u64> {
    use libproc::libproc::{bsd_info::BSDInfo, proc_pid::pidinfo};
    let info = pidinfo::<BSDInfo>(i32::try_from(pid).ok()?, 0).ok()?;
    Some(info.pbi_start_tvsec.saturating_mul(1_000_000).saturating_add(info.pbi_start_tvusec))
}

/// Best-effort foreground process for the pty whose shell has the given `pid`.
///
/// The name is a normalized basename. Windows also reports whether the selected
/// foreground process requires a privilege warning; other platforms leave that
/// field false because process-level privilege is captured at native startup.
#[cfg(target_os = "macos")]
pub fn foreground_process_info(pid: u32) -> Option<ForegroundProcess> {
    macos::foreground_process(pid).map(|name| ForegroundProcess { name, privileged: false })
}

/// Best-effort foreground processes for several macOS pty shell pids.
///
/// One process-table snapshot serves every input pid; results keep input order, and a pid
/// that left or cannot be read yields `None` on its own.
#[cfg(target_os = "macos")]
pub fn foreground_processes_info(pids: &[u32]) -> Vec<Option<ForegroundProcess>> {
    macos::foreground_processes(pids)
        .into_iter()
        .map(|name| name.map(|name| ForegroundProcess { name, privileged: false }))
        .collect()
}

/// Whether macOS process `pid` has its terminal's foreground: its own process group holds it, or
/// no group does. `None` when the process is gone or cannot be read.
#[cfg(target_os = "macos")]
pub(crate) fn owns_foreground(pid: u32) -> Option<bool> {
    macos::owns_foreground(pid)
}

/// Best-effort foreground process for the deepest Windows shell descendant.
#[cfg(windows)]
pub fn foreground_process_info(pid: u32) -> Option<ForegroundProcess> {
    crate::foreground_proc::current_foreground_process(pid)
        .map(|process| ForegroundProcess { name: process.name, privileged: process.privileged })
}

/// Reports no foreground process on platforms without an implementation.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn foreground_process_info(_pid: u32) -> Option<ForegroundProcess> {
    None
}

/// Best-effort foreground processes for several Windows pty shell pids.
///
/// One native process-table snapshot serves every input pid. Results preserve
/// input order and represent per-process races independently with `None`.
#[cfg(windows)]
pub fn foreground_processes_info(pids: &[u32]) -> Vec<Option<ForegroundProcess>> {
    crate::foreground_proc::current_foreground_processes(pids)
        .into_iter()
        .map(|process| {
            process.map(|process| ForegroundProcess {
                name: process.name,
                privileged: process.privileged,
            })
        })
        .collect()
}

/// Best-effort foreground process name for tab-title icon matching.
pub fn foreground_process(pid: u32) -> Option<String> {
    foreground_process_info(pid).map(|process| process.name)
}

pub use sonicterm_types::normalize_proc_name;

#[cfg(target_os = "macos")]
#[path = "proc_info_macos.rs"]
mod macos;

/// The deepest descendant of `root` in `links`, a list of `(child, parent)` pid pairs, or `root`
/// itself when it has none. A process snapshot is not atomic, so pid reuse can link pids in a
/// cycle; each pid is visited at most once, which bounds the walk by the number of links.
#[cfg(test)]
pub(crate) fn deepest_descendant(root: u32, links: &[(u32, u32)]) -> u32 {
    deepest_in(root, &children_by_parent(links))
}

/// Each parent's children from `(child, parent)` pairs, in the order `links` lists them, so a
/// walk over the index visits children exactly as a scan of `links` would.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn children_by_parent(links: &[(u32, u32)]) -> std::collections::HashMap<u32, Vec<u32>> {
    let mut children: std::collections::HashMap<u32, Vec<u32>> =
        std::collections::HashMap::with_capacity(links.len());
    for &(child, parent) in links {
        children.entry(parent).or_default().push(child);
    }
    children
}

/// [`deepest_descendant`] over a [`children_by_parent`] index: the walk is linear in the links
/// it reaches, and the first child to reach a new depth wins, as in the unindexed walk.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn deepest_in(root: u32, children: &std::collections::HashMap<u32, Vec<u32>>) -> u32 {
    deepest_counting(root, children, &mut 0)
}

/// [`deepest_in`], adding to `examined` one per child link the walk reads, so tests can hold the
/// walk to a linear bound in the links it reaches.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn deepest_counting(
    root: u32,
    children: &std::collections::HashMap<u32, Vec<u32>>,
    examined: &mut usize,
) -> u32 {
    let mut deepest = root;
    let mut deepest_depth = 0usize;
    let mut visited = std::collections::HashSet::new();
    visited.insert(root);
    let mut frontier: Vec<(u32, usize)> = vec![(root, 0)];
    while let Some((current, depth)) = frontier.pop() {
        for &child in children.get(&current).map_or(&[][..], Vec::as_slice) {
            *examined += 1;
            if !visited.insert(child) {
                // When: `child` was already `visited` (a cycle or a repeated link), skip it.
                continue;
            }
            let next = depth + 1;
            if next > deepest_depth {
                deepest_depth = next;
                deepest = child;
            }
            frontier.push((child, next));
        }
    }
    deepest
}

#[cfg(test)]
#[path = "proc_info_tests.rs"]
mod proc_info_tests;
