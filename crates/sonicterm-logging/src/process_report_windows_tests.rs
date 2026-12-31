//! What a Windows process snapshot reports for a pid the system no longer knows.

use super::*;

/// Contract: a process that left the system after the snapshot listed it samples as absent. Windows
/// hands out pids from the bottom of the range, so the highest multiple of four names no process.
#[test]
fn a_listed_pid_without_a_process_is_absent() {
    let gone_pid = u32::MAX - 3;
    let table =
        Table { entries: HashMap::from([(gone_pid, (std::process::id(), "gone.exe".to_owned()))]) };
    assert!(table.name(gone_pid).is_none());
}

/// Contract: a listed process that is still running keeps its name.
#[test]
fn a_listed_running_process_keeps_its_name() {
    let own_pid = std::process::id();
    let table = Table { entries: HashMap::from([(own_pid, (0, "own.exe".to_owned()))]) };
    assert_eq!(table.name(own_pid).as_deref(), Some("own.exe"));
}
