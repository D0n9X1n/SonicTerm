use std::mem::{offset_of, size_of};
use std::os::fd::AsRawFd;

use super::*;

/// Native vnode reads must match the Darwin ABI, including fields between flags and offset.
#[test]
fn native_layout_matches_bsd_and_vnode_contracts() {
    assert_eq!(size_of::<ProcFileInfo>(), 24);
    assert_eq!(offset_of!(ProcFileInfo, fi_status), 4);
    assert_eq!(offset_of!(ProcFileInfo, fi_offset), 8);
    assert_eq!(offset_of!(ProcFileInfo, fi_type), 16);
    assert_eq!(offset_of!(ProcFileInfo, fi_guardflags), 20);
    assert_eq!(offset_of!(VnodeFdInfo, vnode), 24);
    assert_eq!(size_of::<VnodeFdInfo>(), 176);
    assert_eq!(size_of::<libc::proc_bsdshortinfo>(), 64);
    assert_eq!(offset_of!(libc::proc_bsdshortinfo, pbsi_ppid), 4);
    assert_eq!(offset_of!(libc::proc_bsdshortinfo, pbsi_pgid), 8);
    assert_eq!(offset_of!(libc::proc_bsdshortinfo, pbsi_flags), 32);
    assert_eq!(size_of::<libc::proc_bsdinfo>(), 136);
    assert_eq!(offset_of!(libc::proc_bsdinfo, pbi_pgid), 100);
    assert_eq!(offset_of!(libc::proc_bsdinfo, e_tdev), 108);
    assert_eq!(offset_of!(libc::proc_bsdinfo, e_tpgid), 112);
}

/// Only an exact byte count permits reading a native payload; positive shorts never consult stale errno.
#[test]
fn native_reply_requires_exact_size_and_reads_errno_only_on_failure() {
    for returned in [1, 175, 177] {
        assert_eq!(
            classify_reply(returned, 176, || panic!("positive reply read errno")),
            NativeReply::Unknown
        );
    }
    assert_eq!(classify_reply(176, 176, || panic!("success read errno")), NativeReply::Complete);
    for returned in [0, -1] {
        for (error, expected) in [
            (libc::EPERM, NativeReply::PermissionDenied),
            (libc::EACCES, NativeReply::PermissionDenied),
            (libc::ESRCH, NativeReply::Gone),
            (libc::EBADF, NativeReply::Unknown),
        ] {
            let mut reads = 0;
            assert_eq!(
                classify_reply(returned, 176, || {
                    reads += 1;
                    error
                }),
                expected
            );
            assert_eq!(reads, 1, "capture errno exactly once immediately after failure");
        }
    }
    assert_eq!(native_arguments(u32::MAX, 176), None);
    assert_eq!(native_arguments(10, usize::MAX), None);
    assert_eq!(native_arguments(0, 176), None);
    assert_eq!(native_arguments(10, 176), Some((10, 176)));
}

/// Permission-denied full BSD reads fall back to short parent/group data without inventing terminal metadata.
#[test]
fn restricted_full_metadata_uses_exact_short_bsd_rows() {
    for error in [libc::EPERM, libc::EACCES] {
        let mut flavors = Vec::new();
        let row = process_row_with(
            20,
            |pid, flavor, buffer, length| {
                assert_eq!(pid, 20);
                flavors.push(flavor);
                if flavor == libc::PROC_PIDTBSDINFO {
                    assert_eq!(length as usize, size_of::<libc::proc_bsdinfo>());
                    return -1;
                }
                assert_eq!(flavor, libc::PROC_PIDT_SHORTBSDINFO);
                assert_eq!(length as usize, size_of::<libc::proc_bsdshortinfo>());
                let short = {
                    // SAFETY: the short-BSD flavor provides a writable, aligned proc_bsdshortinfo buffer.
                    unsafe { &mut *buffer.cast::<libc::proc_bsdshortinfo>() }
                };
                assert_eq!(short.pbsi_pid, 0, "native buffers start initialized");
                short.pbsi_pid = 20;
                short.pbsi_ppid = 10;
                short.pbsi_pgid = 20;
                length
            },
            || error,
        )
        .unwrap();
        assert_eq!(flavors, [libc::PROC_PIDTBSDINFO, libc::PROC_PIDT_SHORTBSDINFO]);
        assert_eq!(row, ProcessRow { pid: 20, parent: 10, group: 20, terminal: None });
    }
}

/// Full BSD replies supply tty ownership only on exact completion; shorts, gone pids and casts never leak partial fields.
#[test]
fn metadata_ignores_short_gone_and_unrepresentable_replies() {
    let full_size = size_of::<libc::proc_bsdinfo>() as i32;
    for returned in [1, full_size - 1, full_size + 1, full_size] {
        let row = process_row_with(
            20,
            |_, flavor, buffer, length| {
                assert_eq!(flavor, libc::PROC_PIDTBSDINFO);
                assert_eq!(length, full_size);
                let full = {
                    // SAFETY: the full-BSD flavor provides a writable, aligned proc_bsdinfo buffer.
                    unsafe { &mut *buffer.cast::<libc::proc_bsdinfo>() }
                };
                full.pbi_pid = 20;
                full.pbi_ppid = 10;
                full.pbi_pgid = 20;
                full.e_tdev = 77;
                full.e_tpgid = 30;
                returned
            },
            || panic!("positive metadata reply read errno"),
        );
        let expected = (returned == full_size).then_some(ProcessRow {
            pid: 20,
            parent: 10,
            group: 20,
            terminal: Some((77, 30)),
        });
        assert_eq!(row, expected);
    }
    assert_eq!(
        process_row_with(
            20,
            |_, flavor, _, _| {
                assert_eq!(flavor, libc::PROC_PIDTBSDINFO);
                -1
            },
            || libc::ESRCH
        ),
        None
    );
    assert_eq!(
        process_row_with(
            u32::MAX,
            |_, _, _, _| panic!("pid cast wrapped"),
            || panic!("no syscall")
        ),
        None
    );
    for short_reply in [1, 63, 65, 0] {
        assert_eq!(
            process_row_with(
                20,
                |_, flavor, _, _| {
                    if flavor == libc::PROC_PIDTBSDINFO {
                        -1
                    } else {
                        short_reply
                    }
                },
                || libc::EPERM
            ),
            None
        );
    }
}

/// Descriptor facts distinguish access denial and disappearance from malformed replies and non-character vnodes.
#[test]
fn descriptor_facts_require_complete_character_device_identity() {
    for (vnode_type, device, expected) in [
        (VNODE_CHARACTER, 77, DescriptorFact::Matches),
        (VNODE_CHARACTER, 78, DescriptorFact::Other),
        (1, 77, DescriptorFact::Other),
    ] {
        let fact = descriptor_with(
            20,
            1,
            77,
            |pid, descriptor, buffer, length| {
                assert_eq!((pid, descriptor), (20, 1));
                assert_eq!(length as usize, size_of::<VnodeFdInfo>());
                let vnode = {
                    // SAFETY: descriptor_with supplies a writable, aligned VnodeFdInfo buffer of the asserted size.
                    unsafe { &mut *buffer.cast::<VnodeFdInfo>() }
                };
                vnode.vnode.vi_type = vnode_type;
                vnode.vnode.vi_stat.vst_rdev = device;
                length
            },
            || panic!("exact reply read errno"),
        );
        assert_eq!(fact, expected);
    }
    for returned in [1, 175, 177] {
        assert_eq!(
            descriptor_with(
                20,
                1,
                77,
                |_, _, _, _| returned,
                || panic!("positive reply read errno")
            ),
            DescriptorFact::Unknown
        );
    }
    for (error, expected) in [
        (libc::EPERM, DescriptorFact::PermissionUnknown),
        (libc::EACCES, DescriptorFact::PermissionUnknown),
        (libc::ESRCH, DescriptorFact::Gone),
        (libc::EBADF, DescriptorFact::Unknown),
    ] {
        assert_eq!(descriptor_with(20, 1, 77, |_, _, _, _| -1, || error), expected);
    }
    assert_eq!(
        descriptor_with(
            u32::MAX,
            1,
            77,
            |_, _, _, _| panic!("pid cast wrapped"),
            || panic!("no syscall")
        ),
        DescriptorFact::Unknown
    );
}

/// An owned PTY slave matches its fstat device, while explicitly opened pipe, file, and null descriptors do not.
#[test]
fn owned_pty_slave_matches_but_pipe_file_and_null_do_not() {
    use portable_pty::{native_pty_system, PtySize};
    use std::os::unix::fs::OpenOptionsExt;

    let pair = native_pty_system()
        .openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .unwrap();
    let slave = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(pair.master.tty_name().unwrap())
        .unwrap();
    let mut metadata: libc::stat = {
        // SAFETY: stat is an integer-only C record, initialized before fstat writes into it.
        unsafe { std::mem::zeroed() }
    };
    assert_eq!(
        // SAFETY: slave is owned and live, and metadata points to a writable stat record.
        unsafe { libc::fstat(slave.as_raw_fd(), &mut metadata) },
        0
    );
    assert_eq!(metadata.st_mode & libc::S_IFMT, libc::S_IFCHR);
    let device = metadata.st_rdev as u32;
    assert!(device != 0 && device != u32::MAX);
    let pid = std::process::id();
    assert_eq!(descriptor_fact(pid, slave.as_raw_fd(), device), DescriptorFact::Matches);
    let file = tempfile::tempfile().unwrap();
    let null = std::fs::File::open("/dev/null").unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    for descriptor in [file.as_raw_fd(), null.as_raw_fd(), reader.as_raw_fd(), writer.as_raw_fd()] {
        assert!(!matches!(
            descriptor_fact(pid, descriptor, device),
            DescriptorFact::Matches | DescriptorFact::PermissionUnknown
        ));
    }
}

/// Native metadata for this owned process reports its real pid and parent, with no child process needed.
#[test]
fn native_snapshot_row_reports_the_current_process_identity() {
    let pid = std::process::id();
    let row = process_row(pid).expect("own process metadata is readable");
    assert_eq!(row.pid, pid);
    assert_eq!(
        row.parent,
        // SAFETY: getppid reads the current process parent and has no pointer preconditions.
        unsafe { libc::getppid() } as u32
    );
}
