//! Exact-size Darwin process metadata and terminal descriptor probes.

use std::mem::{offset_of, size_of};

use crate::fg_select::{DescriptorFact, ProcessRow, ProcessSnapshot};

const PROC_PIDFDVNODEINFO: i32 = 1;
// Darwin's vtype enumeration identifies character vnodes with VCHR, independently of stat mode.
const VNODE_CHARACTER: i32 = 4;

#[repr(C)]
struct ProcFileInfo {
    fi_openflags: u32,
    fi_status: u32,
    fi_offset: libc::off_t,
    fi_type: i32,
    fi_guardflags: u32,
}

#[repr(C)]
struct VnodeFdInfo {
    file: ProcFileInfo,
    vnode: libc::vnode_info,
}

const _: () = {
    assert!(size_of::<ProcFileInfo>() == 24);
    assert!(offset_of!(ProcFileInfo, fi_offset) == 8);
    assert!(offset_of!(VnodeFdInfo, vnode) == 24);
    assert!(size_of::<VnodeFdInfo>() == 176);
    assert!(size_of::<libc::proc_bsdshortinfo>() == 64);
    assert!(offset_of!(libc::proc_bsdshortinfo, pbsi_pgid) == 8);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeReply {
    Complete,
    PermissionDenied,
    Gone,
    Unknown,
}

fn native_arguments(pid: u32, length: usize) -> Option<(i32, i32)> {
    let pid = i32::try_from(pid).ok().filter(|pid| *pid > 0)?;
    Some((pid, i32::try_from(length).ok()?))
}

fn classify_reply(returned: i32, expected: i32, errno: impl FnOnce() -> i32) -> NativeReply {
    if returned <= 0 {
        // When: `returned` is nonpositive, capture errno immediately; positive shorts never inspect it.
        return match errno() {
            libc::EPERM | libc::EACCES => NativeReply::PermissionDenied,
            libc::ESRCH => NativeReply::Gone,
            _ => NativeReply::Unknown,
        };
    }
    if returned == expected {
        NativeReply::Complete
    } else {
        // When: returned differs from expected, the buffer cannot be interpreted as a complete record.
        NativeReply::Unknown
    }
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn process_row(pid: u32) -> Option<ProcessRow> {
    process_row_with(
        pid,
        |pid, flavor, buffer, length| {
            // SAFETY: process_row_with supplies the matching initialized BSD record and its checked size.
            unsafe { libc::proc_pidinfo(pid, flavor, 0, buffer, length) }
        },
        last_errno,
    )
}

fn process_row_with(
    pid: u32,
    mut read: impl FnMut(i32, i32, *mut libc::c_void, i32) -> i32,
    mut errno: impl FnMut() -> i32,
) -> Option<ProcessRow> {
    let (native_pid, full_size) = native_arguments(pid, size_of::<libc::proc_bsdinfo>())?;
    let mut full: libc::proc_bsdinfo = {
        // SAFETY: proc_bsdinfo contains only integer fields and arrays, so zero initializes every field.
        unsafe { std::mem::zeroed() }
    };
    let returned = read(
        native_pid,
        libc::PROC_PIDTBSDINFO,
        (&mut full as *mut libc::proc_bsdinfo).cast(),
        full_size,
    );
    match classify_reply(returned, full_size, &mut errno) {
        NativeReply::Complete => Some(ProcessRow {
            pid,
            parent: full.pbi_ppid,
            group: full.pbi_pgid,
            terminal: Some((full.e_tdev, full.e_tpgid)),
        }),
        NativeReply::PermissionDenied => {
            // When: `classify_reply` reports PermissionDenied, so short BSD may supply parent/group but never a tty.
            let (_, short_size) = native_arguments(pid, size_of::<libc::proc_bsdshortinfo>())?;
            let mut short: libc::proc_bsdshortinfo = {
                // SAFETY: proc_bsdshortinfo is an integer-only C record, including its reserved padding.
                unsafe { std::mem::zeroed() }
            };
            let returned = read(
                native_pid,
                libc::PROC_PIDT_SHORTBSDINFO,
                (&mut short as *mut libc::proc_bsdshortinfo).cast(),
                short_size,
            );
            if classify_reply(returned, short_size, &mut errno) != NativeReply::Complete {
                // When: `classify_reply` rejects returned against short_size, so no partial field may form a row.
                return None;
            }
            Some(ProcessRow {
                pid,
                parent: short.pbsi_ppid,
                group: short.pbsi_pgid,
                terminal: None,
            })
        }
        NativeReply::Gone | NativeReply::Unknown => None,
    }
}

fn descriptor_fact(pid: u32, descriptor: i32, terminal: u32) -> DescriptorFact {
    descriptor_with(
        pid,
        descriptor,
        terminal,
        |pid, descriptor, buffer, length| {
            // SAFETY: descriptor_with supplies an initialized VnodeFdInfo buffer and its checked size.
            unsafe { libc::proc_pidfdinfo(pid, descriptor, PROC_PIDFDVNODEINFO, buffer, length) }
        },
        last_errno,
    )
}

fn descriptor_with(
    pid: u32,
    descriptor: i32,
    terminal: u32,
    read: impl FnOnce(i32, i32, *mut libc::c_void, i32) -> i32,
    errno: impl FnOnce() -> i32,
) -> DescriptorFact {
    let Some((pid, length)) = native_arguments(pid, size_of::<VnodeFdInfo>()) else {
        // When: pid or buffer size cannot fit the native ABI, do not call the syscall with a wrapped value.
        return DescriptorFact::Unknown;
    };
    let mut info: VnodeFdInfo = {
        // SAFETY: VnodeFdInfo and its nested libc records contain only integers and integer arrays.
        unsafe { std::mem::zeroed() }
    };
    let returned = read(pid, descriptor, (&mut info as *mut VnodeFdInfo).cast(), length);
    match classify_reply(returned, length, errno) {
        NativeReply::Complete => {
            if info.vnode.vi_type == VNODE_CHARACTER && info.vnode.vi_stat.vst_rdev == terminal {
                DescriptorFact::Matches
            } else {
                // When: info is not a character vnode on terminal, its descriptor does not face this tty.
                DescriptorFact::Other
            }
        }
        NativeReply::PermissionDenied => DescriptorFact::PermissionUnknown,
        NativeReply::Gone => DescriptorFact::Gone,
        NativeReply::Unknown => DescriptorFact::Unknown,
    }
}

/// Whether `pid`'s process group holds its terminal's foreground, or no group does; one read.
pub(super) fn owns_foreground(pid: u32) -> Option<bool> {
    let row = process_row(pid)?;
    let (_, foreground) = row.terminal?;
    Some(foreground == 0 || foreground == row.group)
}

/// Resolve one root through the same batch selector used for several panes.
pub(super) fn foreground_process(pid: u32) -> Option<String> {
    foreground_processes(&[pid]).pop().flatten()
}

/// Read one ordered process snapshot and build its indexes once for every root in the batch.
pub(super) fn foreground_processes(pids: &[u32]) -> Vec<Option<String>> {
    use libproc::libproc::proc_pid::pidpath;
    use libproc::processes::{pids_by_type, ProcFilter};

    let Ok(all) = pids_by_type(ProcFilter::All) else {
        // When: `pids_by_type` cannot list processes, so no root in this batch can be resolved.
        return pids.iter().map(|_| None).collect();
    };
    let rows: Vec<_> = all.into_iter().filter_map(process_row).collect();
    let snapshot = ProcessSnapshot::new(&rows);
    pids.iter()
        .map(|&root| {
            snapshot.select(root, descriptor_fact, |pid| {
                let native_pid = i32::try_from(pid).ok().filter(|pid| *pid > 0)?;
                let path = pidpath(native_pid).ok()?;
                Some(super::normalize_proc_name(&path))
            })
        })
        .collect()
}

#[cfg(test)]
#[path = "proc_info_macos_tests.rs"]
mod proc_info_macos_tests;
