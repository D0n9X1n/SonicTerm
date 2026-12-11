//! Foreground process selection over one ordered process snapshot.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// Parent/group metadata; only a full native row supplies terminal device and foreground group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProcessRow {
    pub(crate) pid: u32,
    pub(crate) parent: u32,
    pub(crate) group: u32,
    pub(crate) terminal: Option<(u32, u32)>,
}

/// A descriptor's relationship to the root terminal, keeping access denial distinct from other unknowns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DescriptorFact {
    Matches,
    Other,
    PermissionUnknown,
    Unknown,
    Gone,
}

/// One batch's indexed rows and ordered parent-child links, reused for every pane root.
pub(crate) struct ProcessSnapshot {
    rows: HashMap<u32, ProcessRow>,
    children: HashMap<u32, Vec<u32>>,
}

impl ProcessSnapshot {
    /// Index metadata once while preserving every input link's order for the legacy walk.
    pub(crate) fn new(rows: &[ProcessRow]) -> Self {
        let links: Vec<_> = rows.iter().map(|row| (row.pid, row.parent)).collect();
        let mut indexed = HashMap::with_capacity(rows.len());
        for row in rows {
            indexed.entry(row.pid).or_insert(*row);
        }
        Self { rows: indexed, children: crate::proc_info::children_by_parent(&links) }
    }

    /// Select a readable foreground identity, probing descriptors only for reachable group members.
    pub(crate) fn select<T>(
        &self,
        root: u32,
        mut descriptor: impl FnMut(u32, i32, u32) -> DescriptorFact,
        mut path: impl FnMut(u32) -> Option<T>,
    ) -> Option<T> {
        let fallback = || crate::proc_info::deepest_in(root, &self.children);
        let terminal = self.rows.get(&root).and_then(|row| row.terminal);
        let Some((device, foreground)) = terminal
            .filter(|&(device, foreground)| device != 0 && device != u32::MAX && foreground > 0)
        else {
            // When: root terminal metadata is missing or invalid, retain the ordered deepest walk.
            return path(fallback());
        };
        if self.rows[&root].group == foreground {
            // When: the root owns `foreground`, descendants are background work, even if its path is unreadable.
            return path(root);
        }

        let mut visited = HashSet::from([root]);
        let mut frontier = vec![(root, 0usize)];
        let mut ranked = Vec::new();
        let mut gone = HashSet::new();
        while let Some((parent, depth)) = frontier.pop() {
            for &pid in self.children.get(&parent).map_or(&[][..], Vec::as_slice) {
                if !visited.insert(pid) {
                    // When: `pid` was visited through a duplicate or cycle, neither traverse nor probe it again.
                    continue;
                }
                frontier.push((pid, depth + 1));
                let Some(row) = self.rows.get(&pid).filter(|row| row.group == foreground) else {
                    // When: `pid` is outside the foreground group, traverse its children without probing its descriptors.
                    continue;
                };
                let stdout = descriptor(row.pid, 1, device);
                let stdin = descriptor(row.pid, 0, device);
                if stdout == DescriptorFact::Gone || stdin == DescriptorFact::Gone {
                    // When: `stdout` or `stdin` reports Gone, so exclude this pid from paths and fallback.
                    gone.insert(pid);
                    continue;
                }
                let eligible = |fact| {
                    matches!(fact, DescriptorFact::Matches | DescriptorFact::PermissionUnknown)
                };
                let tier = if eligible(stdout) {
                    0
                } else if eligible(stdin) {
                    // When: stdout is ineligible but `stdin` reaches the terminal, prefer it over group-only members.
                    1
                } else {
                    // When: neither stdout nor stdin is eligible, retain this foreground member in the last tier.
                    2
                };
                ranked.push((tier, Reverse(depth + 1), Reverse(pid)));
            }
        }
        ranked.sort_unstable();
        let mut attempted = HashSet::new();
        for (_, _, Reverse(pid)) in ranked {
            attempted.insert(pid);
            if let Some(identity) = path(pid) {
                // When: this ranked `pid` still has a readable path, lower-ranked candidates cannot win.
                return Some(identity);
            }
        }
        let legacy = fallback();
        if attempted.contains(&legacy) || gone.contains(&legacy) {
            // When: `legacy` already failed or disappeared, retrying it cannot provide another candidate.
            return None;
        }
        path(legacy)
    }
}

#[cfg(test)]
#[path = "fg_select_tests.rs"]
mod fg_select_tests;
