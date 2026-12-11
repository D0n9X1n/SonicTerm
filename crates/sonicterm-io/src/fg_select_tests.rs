use std::collections::HashMap;

use super::{DescriptorFact, ProcessRow, ProcessSnapshot};

fn row(pid: u32, parent: u32, group: u32) -> ProcessRow {
    ProcessRow { pid, parent, group, terminal: None }
}

fn shell(foreground_group: u32) -> ProcessRow {
    ProcessRow { terminal: Some((77, foreground_group)), ..row(10, 1, 10) }
}

fn choose(rows: &[ProcessRow], descriptors: &[(u32, i32, DescriptorFact)]) -> Option<u32> {
    ProcessSnapshot::new(rows).select(
        10,
        |pid, descriptor, terminal| {
            assert_eq!(terminal, 77);
            descriptors
                .iter()
                .find(|entry| entry.0 == pid && entry.1 == descriptor)
                .map_or(DescriptorFact::Other, |entry| entry.2)
        },
        Some,
    )
}

/// A terminal-facing Claude owns the foreground while deeper npm, Node, and caffeinate helpers use pipes or null.
#[test]
fn terminal_facing_claude_outranks_deeper_piped_helpers() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 20), row(40, 30, 20), row(50, 20, 20)];
    let names =
        HashMap::from([(10, "zsh"), (20, "claude"), (30, "npm"), (40, "node"), (50, "caffeinate")]);
    let selected = ProcessSnapshot::new(&rows).select(
        10,
        |pid, descriptor, _| {
            if pid == 20 && descriptor == 1 {
                DescriptorFact::Matches
            } else {
                DescriptorFact::Other
            }
        },
        |pid| names.get(&pid).copied(),
    );
    assert_eq!(selected, Some("claude"));
}

/// An interactive editor beneath its script wrapper wins when both attach stdout to the terminal.
#[test]
fn deeper_interactive_editor_outranks_script_wrapper() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 20)];
    assert_eq!(
        choose(&rows, &[(20, 1, DescriptorFact::Matches), (30, 1, DescriptorFact::Matches)]),
        Some(30)
    );
}

/// Pipeline output takes precedence over a deeper process that only reads the terminal.
#[test]
fn stdout_tier_precedes_stdin_then_group_only() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 20), row(40, 30, 20)];
    assert_eq!(
        choose(&rows, &[(20, 1, DescriptorFact::Matches), (30, 0, DescriptorFact::Matches)]),
        Some(20)
    );
    assert_eq!(choose(&rows, &[(30, 0, DescriptorFact::Matches)]), Some(30));
    assert_eq!(choose(&rows, &[]), Some(40));
}

/// Restricted descendants retain group membership; permission-unknown descriptors rank alongside confirmed terminal descriptors.
#[test]
fn permission_unknown_is_eligible_without_inventing_a_terminal() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 20)];
    assert_eq!(rows[2].terminal, None);
    assert_eq!(
        choose(
            &rows,
            &[(20, 1, DescriptorFact::Matches), (30, 1, DescriptorFact::PermissionUnknown)]
        ),
        Some(30)
    );
    assert_eq!(
        choose(
            &rows,
            &[(20, 0, DescriptorFact::Matches), (30, 0, DescriptorFact::PermissionUnknown)]
        ),
        Some(30)
    );
    assert_eq!(
        choose(&rows, &[(20, 1, DescriptorFact::Matches), (30, 1, DescriptorFact::Unknown)]),
        Some(20)
    );
}

/// A shell that owns its foreground group remains the title source even while a background child is deeper.
#[test]
fn foreground_shell_ignores_background_children_and_descriptor_queries() {
    let rows = [shell(10), row(20, 10, 20), row(30, 20, 20)];
    let snapshot = ProcessSnapshot::new(&rows);
    assert_eq!(
        snapshot.select(10, |_, _, _| panic!("background descriptor queried"), Some),
        Some(10)
    );
    let mut paths = Vec::new();
    assert_eq!(
        snapshot.select(
            10,
            |_, _, _| panic!("background descriptor queried"),
            |pid| {
                paths.push(pid);
                None::<u32>
            }
        ),
        None
    );
    assert_eq!(paths, [10], "an unreadable foreground shell must not expose a background job");
}

/// Invalid or missing root metadata keeps the ordered legacy walk and never probes descriptors.
#[test]
fn invalid_terminal_or_missing_group_preserves_legacy_first_listed_tie() {
    for terminal in [None, Some((0, 20)), Some((u32::MAX, 20)), Some((77, 0)), Some((77, 99))] {
        let rows = [ProcessRow { terminal, ..shell(20) }, row(20, 10, 20), row(30, 10, 20)];
        let snapshot = ProcessSnapshot::new(&rows);
        assert_eq!(
            snapshot.select(10, |_, _, _| panic!("irrelevant descriptor queried"), Some),
            Some(20)
        );
    }
    let rows = [row(20, 10, 20), row(30, 10, 20)];
    assert_eq!(
        ProcessSnapshot::new(&rows).select(10, |_, _, _| panic!("root missing"), Some),
        Some(20)
    );
    assert_eq!(
        ProcessSnapshot::new(&[]).select(10, |_, _, _| panic!("empty snapshot"), Some),
        Some(10)
    );
}

/// Only reachable members of the foreground group need descriptor syscalls; other roots share the same index.
#[test]
fn probes_only_reachable_foreground_candidates_in_a_reused_snapshot() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 30), row(40, 30, 20), row(50, 1, 20)];
    let snapshot = ProcessSnapshot::new(&rows);
    let mut probes = Vec::new();
    assert_eq!(
        snapshot.select(
            10,
            |pid, descriptor, terminal| {
                probes.push((pid, descriptor, terminal));
                DescriptorFact::Other
            },
            Some
        ),
        Some(40)
    );
    probes.sort_unstable();
    assert_eq!(probes, [(20, 0, 77), (20, 1, 77), (40, 0, 77), (40, 1, 77)]);
    assert_eq!(snapshot.select(50, |_, _, _| panic!("no root terminal"), Some), Some(50));
}

/// Foreground ties use descending pid, unlike the first-listed tie retained for metadata-free fallback.
#[test]
fn foreground_ties_prefer_higher_pid_and_deduplicate_cycles() {
    let rows = [
        shell(20),
        row(20, 10, 20),
        row(30, 10, 20),
        row(30, 10, 20),
        row(10, 30, 10),
        row(30, 30, 20),
    ];
    let snapshot = ProcessSnapshot::new(&rows);
    let mut probes = Vec::new();
    let mut paths = Vec::new();
    let selected = snapshot.select(
        10,
        |pid, descriptor, _| {
            probes.push((pid, descriptor));
            DescriptorFact::Matches
        },
        |pid| {
            paths.push(pid);
            Some(pid)
        },
    );
    assert_eq!(selected, Some(30));
    probes.sort_unstable();
    assert_eq!(probes, [(20, 0), (20, 1), (30, 0), (30, 1)]);
    assert_eq!(paths, [30]);
}

/// A vanished highest-ranked row is skipped, and an unreadable winner falls through to the next ranked path.
#[test]
fn gone_and_unreadable_winners_try_the_next_candidate() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 20), row(40, 30, 20)];
    let snapshot = ProcessSnapshot::new(&rows);
    let mut paths = Vec::new();
    let selected = snapshot.select(
        10,
        |pid, _, _| {
            if pid == 40 {
                DescriptorFact::Gone
            } else {
                DescriptorFact::Matches
            }
        },
        |pid| {
            paths.push(pid);
            (pid != 30).then_some(pid)
        },
    );
    assert_eq!(selected, Some(20));
    assert_eq!(paths, [30, 20]);
    assert_eq!(
        choose(
            &rows,
            &[
                (40, 1, DescriptorFact::Matches),
                (40, 0, DescriptorFact::Gone),
                (20, 1, DescriptorFact::Matches)
            ]
        ),
        Some(20)
    );
}

/// Exhausted foreground paths use the original deepest descendant once, but never retry an already rejected or gone pid.
#[test]
fn unreadable_foreground_candidates_use_legacy_fallback_without_duplicate_paths() {
    let rows = [shell(20), row(20, 10, 20), row(30, 20, 30)];
    let mut paths = Vec::new();
    let selected = ProcessSnapshot::new(&rows).select(
        10,
        |_, _, _| DescriptorFact::Matches,
        |pid| {
            paths.push(pid);
            (pid == 30).then_some(pid)
        },
    );
    assert_eq!(selected, Some(30));
    assert_eq!(paths, [20, 30]);
    let rows = [shell(20), row(20, 10, 20)];
    assert_eq!(
        ProcessSnapshot::new(&rows).select(
            10,
            |_, _, _| DescriptorFact::Gone,
            |_| panic!("gone pid path queried")
        ),
        None::<u32>
    );
    let mut paths = Vec::new();
    assert_eq!(
        ProcessSnapshot::new(&rows).select(
            10,
            |_, _, _| DescriptorFact::Other,
            |pid| {
                paths.push(pid);
                None::<u32>
            }
        ),
        None
    );
    assert_eq!(paths, [20]);
}
