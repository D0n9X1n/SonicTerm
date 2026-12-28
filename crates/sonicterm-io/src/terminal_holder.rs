//! Which process a pane's terminal belongs to right now: the one it was started with, which is
//! an idle shell at its prompt, or a program that one runs.
//!
//! Asked once when the user closes something, so each platform reads only what it must. Every read
//! is of local process metadata and none waits for the program, however busy or stuck it is. macOS
//! and Linux compare the terminal's foreground process group with the shell's own, so a background
//! job does not count. Windows has no such group: there the newest deepest descendant counts.

/// The process a pane's terminal belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalHolder {
    /// Normalized executable name; empty when it cannot be read.
    pub name: String,
    /// It is the process the pane was started with. After `exec` that process can be any program.
    pub is_root: bool,
}

/// The holder of each terminal whose first process is in `roots`, in the same order; `None` where
/// that process is gone or cannot be read.
#[must_use]
pub fn terminal_holders(roots: &[u32]) -> Vec<Option<TerminalHolder>> {
    platform::holders(roots)
}

#[cfg(target_os = "macos")]
mod platform {
    use super::TerminalHolder;
    use crate::proc_info::{foreground_processes_info, owns_foreground};

    pub(super) fn holders(roots: &[u32]) -> Vec<Option<TerminalHolder>> {
        let owned: Vec<_> = roots.iter().map(|&root| owns_foreground(root)).collect();
        // One process-table snapshot names every holder.
        let names = foreground_processes_info(roots);
        owned
            .into_iter()
            .zip(names)
            .map(|(is_root, process)| {
                let name = process.map(|process| process.name).unwrap_or_default();
                Some(TerminalHolder { name, is_root: is_root? })
            })
            .collect()
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{foreground_group, TerminalHolder};
    use crate::proc_info::normalize_proc_name;

    pub(super) fn holders(roots: &[u32]) -> Vec<Option<TerminalHolder>> {
        roots.iter().map(|&root| holder(root)).collect()
    }

    fn holder(root: u32) -> Option<TerminalHolder> {
        let stat = std::fs::read(format!("/proc/{root}/stat")).ok()?;
        let foreground = foreground_group(&String::from_utf8_lossy(&stat))?;
        // The group is named after its first process, which can have ended before the others.
        let named = foreground.unwrap_or(root);
        let name = std::fs::read(format!("/proc/{named}/comm")).unwrap_or_default();
        let name = normalize_proc_name(String::from_utf8_lossy(&name).trim_end());
        Some(TerminalHolder { name, is_root: foreground.is_none() })
    }
}

#[cfg(windows)]
mod platform {
    use super::{windows_holder, TerminalHolder};
    use crate::foreground_proc::{current_foreground_processes, process_name};

    pub(super) fn holders(roots: &[u32]) -> Vec<Option<TerminalHolder>> {
        roots
            .iter()
            .zip(current_foreground_processes(roots))
            .map(|(&root, leaf)| {
                let leaf = leaf?;
                let root_name = process_name(root).unwrap_or_default();
                Some(windows_holder((root, &root_name), (leaf.pid, &leaf.name)))
            })
            .collect()
    }
}

/// Other platforms have no process metadata to read.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    pub(super) fn holders(roots: &[u32]) -> Vec<Option<super::TerminalHolder>> {
        roots.iter().map(|_| None).collect()
    }
}

/// From a Linux `/proc/<pid>/stat` line, the terminal's foreground process group when it is not
/// the process's own: `Some(None)` when it is, or when the process has no terminal group. `None`
/// for a line that does not parse.
///
/// The name field may hold blanks and parentheses, so the fields are counted after its last `)`:
/// state, parent, group, session, terminal, foreground group.
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
fn foreground_group(stat: &str) -> Option<Option<u32>> {
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace().skip(2);
    let own: i64 = fields.next()?.parse().ok()?;
    let foreground: i64 = fields.nth(2)?.parse().ok()?;
    Some(u32::try_from(foreground).ok().filter(|&group| group != 0 && i64::from(group) != own))
}

/// The holder of a Windows terminal started as process `root`, given its newest deepest descendant
/// `leaf`; both are (pid, name) pairs.
///
/// A console or WSL helper serves the shell, and Git for Windows starts its `bash` through a
/// second one, so those leave the shell as the holder.
#[cfg_attr(not(any(test, windows)), allow(dead_code))]
fn windows_holder(root: (u32, &str), leaf: (u32, &str)) -> TerminalHolder {
    let helper = matches!(leaf.1, "conhost" | "openconsole" | "wslhost" | "wslrelay")
        || (root.1 == "bash" && leaf.1 == "bash")
        || (root.1 == "wsl" && leaf.1 == "wsl");
    if leaf.0 == root.0 || helper {
        // When: `leaf` is the root itself or a `helper`, the shell has the terminal.
        return TerminalHolder { name: root.1.to_owned(), is_root: true };
    }
    TerminalHolder { name: leaf.1.to_owned(), is_root: false }
}

#[cfg(test)]
#[path = "terminal_holder_tests.rs"]
mod terminal_holder_tests;
