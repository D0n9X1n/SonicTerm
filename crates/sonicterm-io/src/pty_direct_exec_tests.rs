use super::*;

/// Run the ignored fixture `name` of this module in a fresh copy of the test binary, where it may
/// change its own session and descriptors, and return whether it passed, with its output.
fn run_fixture(name: &str) -> (bool, String) {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            &format!("pty::pty_direct_exec::pty_direct_exec_tests::{name}"),
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("SONICTERM_DIRECT_EXEC_FIXTURE", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    (output.status.success() && text.contains("1 passed"), format!("{text}{errors}"))
}

/// A fixture runs only when a parent test started it.
fn assert_started_by_parent() {
    assert!(std::env::var_os("SONICTERM_DIRECT_EXEC_FIXTURE").is_some(), "started by the parent");
}

/// Whether `fd` is open in this process.
fn is_open(fd: libc::c_int) -> bool {
    // SAFETY: `fcntl(F_GETFD)` only reads `fd`'s flags; an unused `fd` gives -1.
    unsafe { libc::fcntl(fd, libc::F_GETFD) != -1 }
}

/// Whether `fd` is open with close-on-exec.
fn closes_on_exec(fd: libc::c_int) -> bool {
    let flags =
        // SAFETY: `fcntl(F_GETFD)` only reads `fd`'s flags.
        unsafe { libc::fcntl(fd, libc::F_GETFD) };
    flags != -1 && flags & libc::FD_CLOEXEC != 0
}

/// A copy of `source` at the lowest free number from `from`, inheritable unless `cloexec`.
fn copy_at(source: libc::c_int, from: libc::c_int, cloexec: bool) -> libc::c_int {
    let command = if cloexec { libc::F_DUPFD_CLOEXEC } else { libc::F_DUPFD };
    let copy =
        // SAFETY: `F_DUPFD`/`F_DUPFD_CLOEXEC` copy the live `source` to a new descriptor.
        unsafe { libc::fcntl(source, command, from) };
    assert!(copy >= from, "copied {source} from {from}");
    copy
}

/// A descriptor number well above those open now and below the soft open-files limit, from
/// which `copy_at` finds free numbers: three quarters of the way to the limit, at most 3072.
fn high_fd() -> libc::c_int {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let read =
        // SAFETY: `getrlimit` writes only `limit`.
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
    assert_eq!(read, 0);
    let soft = libc::c_int::try_from(limit.rlim_cur.min(4096)).unwrap_or(4096);
    let from = soft / 4 * 3;
    assert!(from > 16, "a soft limit of {soft} leaves room for the test");
    from
}

/// A NUL-terminated path for `path`.
fn c_path(path: &std::path::Path) -> CString {
    c_string(path.as_os_str()).expect("a path without NUL")
}

/// A descriptor listing entry counts only when its whole name, up to the NUL, is decimal digits
/// that fit a `c_int`.
#[test]
fn a_listing_entry_names_a_descriptor_only_by_its_digits() {
    assert_eq!(descriptor_number(b"12"), Some(12));
    assert_eq!(descriptor_number(b"12\0\0\0"), Some(12), "the NUL and padding end the name");
    assert_eq!(descriptor_number(b"0"), Some(0));
    for name in [&b""[..], b".", b"..", b"1a", b"a1", b"\0"] {
        assert_eq!(descriptor_number(name), None, "{name:?}");
    }
    assert_eq!(descriptor_number(b"99999999999"), None, "a number past c_int is no descriptor");
}

/// One directory record naming `name`, laid out as this system's listing call writes it, padded
/// to 8 bytes; `length` overrides its record length.
fn record(name: &[u8], length: Option<u16>) -> Vec<u8> {
    #[cfg(target_os = "macos")]
    let header = 21;
    #[cfg(not(target_os = "macos"))]
    let header = 19;
    let unpadded = header + name.len() + 1;
    let padded = unpadded.div_ceil(8) * 8;
    let mut bytes = vec![0u8; padded];
    let stated = length.unwrap_or(u16::try_from(padded).expect("short record"));
    bytes[16..18].copy_from_slice(&stated.to_ne_bytes());
    #[cfg(target_os = "macos")]
    bytes[18..20].copy_from_slice(&u16::try_from(name.len()).expect("short name").to_ne_bytes());
    bytes[header..header + name.len()].copy_from_slice(name);
    bytes
}

/// Every record of a directory listing buffer is visited, in order.
#[test]
fn each_record_of_a_listing_is_read_in_order() {
    let mut records = record(b".", None);
    records.extend(record(b"5", None));
    records.extend(record(b"42", None));
    let mut names = Vec::new();
    for_each_name(&records, |name| names.push(descriptor_number(name)));
    assert_eq!(names, [None, Some(5), Some(42)]);
}

/// A zero-length record ends the listing, a record running past the buffer is read up to its end,
/// and a piece shorter than a header holds nothing.
#[test]
fn a_malformed_or_cut_record_stops_the_reading() {
    let mut records = record(b"5", None);
    records.extend(record(b"7", Some(0)));
    records.extend(record(b"9", None));
    let mut names = Vec::new();
    for_each_name(&records, |name| names.push(descriptor_number(name)));
    assert_eq!(names, [Some(5)], "a zero length ends the listing");
    // A record whose length runs past the buffer is read up to the buffer's end.
    let long = record(b"8", Some(4096));
    let mut names = Vec::new();
    for_each_name(&long, |name| names.push(descriptor_number(name)));
    assert_eq!(names, [Some(8)]);
    let mut none = Vec::new();
    for_each_name(&long[..10], |name| none.push(name.to_vec()));
    assert!(none.is_empty(), "a piece shorter than a header holds no record");
}

/// A listing that cannot be opened or read reports itself incomplete, so the caller falls back to
/// the bounded loop.
#[test]
fn a_listing_that_cannot_be_opened_or_read_is_incomplete() {
    let missing = c"/nonexistent-sonicterm-descriptor-listing";
    assert!(!close_listed(missing, &mut [0; 64]), "an unopenable listing is incomplete");
    let root = tempfile::tempdir().expect("tempdir");
    std::fs::write(root.path().join("entry"), b"").expect("write");
    // One byte holds no record, so the first read fails.
    assert!(!close_listed(&c_path(root.path()), &mut [0; 1]), "an unreadable listing");
}

/// A listing read to its end whose entries name no descriptor closes nothing.
#[test]
fn a_listing_without_numbered_entries_closes_nothing() {
    let root = tempfile::tempdir().expect("tempdir");
    for name in ["notes", "x1", "1x"] {
        std::fs::write(root.path().join(name), b"").expect("write");
    }
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let inheritable = copy_at(raw, high_fd(), false);
    assert!(close_listed(&c_path(root.path()), &mut [0; 4096]), "the whole listing was read");
    assert!(is_open(inheritable), "no entry named it");
    // SAFETY: `inheritable` was copied above and is closed once here.
    unsafe {
        libc::close(inheritable);
    }
}

/// The last-resort close loop's bound is the kernel's own descriptor maximum, as the system's
/// `sysctl` reports it, never the open-files limit (unlimited on macOS).
#[cfg(target_os = "macos")]
#[test]
fn the_fallback_bound_is_the_kernels_not_the_open_files_limit() {
    let reported = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.maxfilesperproc"])
        .output()
        .expect("run sysctl");
    let expected: libc::c_int =
        String::from_utf8_lossy(&reported.stdout).trim().parse().expect("a number");
    assert_eq!(ListingRoom::new().expect("room").bound, expected);
}

/// A maximum is taken exactly as the kernel gives it, with no clamp, and anything else is refused:
/// a direct launch never closes up to a guess.
#[test]
fn the_kernels_maximum_is_taken_exactly_or_refused() {
    let raised = (1u64 << 30) + 64;
    assert_eq!(parse_cap(&format!("{raised}\n")).expect("a raised maximum"), raised);
    assert_eq!(fallback_bound(raised).expect("fits c_int"), (1 << 30) + 64, "never clamped");
    for text in ["", "0", "-1", "lots", "12 34"] {
        assert!(parse_cap(text).is_err(), "{text:?}");
    }
    assert!(fallback_bound(1 << 31).is_err(), "a maximum past c_int is refused, not clamped");
}

/// The program's environment is the builder's: its values override the snapshot, removed keys are
/// gone, `SHELL` is always set, and an interior NUL is refused.
#[test]
fn the_environment_keeps_the_builders_values_and_drops_what_it_removed() {
    let snapshot = vec![
        (OsString::from("KEPT"), OsString::from("snapshot")),
        (OsString::from("GONE"), OsString::from("snapshot")),
    ];
    let mut builder = CommandBuilder::new("/bin/true");
    builder.env_clear();
    builder.env("KEPT", "builder");
    builder.env("ADDED", "new");
    let entries = environment(&snapshot, &builder).expect("entries");
    let entries: Vec<&[u8]> = entries.iter().map(|entry| entry.as_bytes()).collect();
    assert!(entries.contains(&&b"KEPT=builder"[..]), "{entries:?}");
    assert!(entries.contains(&&b"ADDED=new"[..]), "{entries:?}");
    assert!(!entries.iter().any(|entry| entry.starts_with(b"GONE=")), "{entries:?}");
    assert!(entries.iter().any(|entry| entry.starts_with(b"SHELL=")), "{entries:?}");
    builder.env("BAD", "a\0b");
    assert!(environment(&snapshot, &builder).is_err(), "an interior NUL is refused");
    assert!(c_string(OsStr::new("a\0b")).is_err());
    let strings = [c_string(OsStr::new("one")).expect("one")];
    let array = pointers(&strings);
    assert_eq!(array.first(), strings[0].as_ptr());
    assert!(pointers(&[]).first().is_null(), "an empty array has no first string");
}

/// The child's closing steps, each run in this fixture process: a listing closes what it names
/// unless it closes on exec, the bounded loop closes what a failed listing missed, the real
/// listing does as well, and the whole step leaves nothing inheritable.
#[test]
#[ignore = "child fixture for the_child_closes_every_inheritable_descriptor"]
fn closing_fixture() {
    assert_started_by_parent();
    let root = tempfile::tempdir().expect("tempdir");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let kept = copy_at(raw, high_fd() + 8, true);
    let listing = root.path().join("listing");
    std::fs::create_dir(&listing).expect("listing");
    let inheritable = copy_at(raw, high_fd(), false);
    for fd in [inheritable, kept] {
        std::fs::write(listing.join(fd.to_string()), b"").expect("entry");
    }
    assert!(close_listed(&c_path(&listing), &mut [0; 4096]));
    assert!(!is_open(inheritable), "a listed inheritable descriptor closes");
    assert!(is_open(kept), "a descriptor that closes on exec stays");
    let inheritable = copy_at(raw, high_fd(), false);
    close_below(inheritable + 1);
    assert!(!is_open(inheritable), "the loop closes below its bound");
    assert!(is_open(kept));
    let inheritable = copy_at(raw, high_fd(), false);
    close_without_range(&mut ListingRoom::with_records(1).expect("room"));
    assert!(!is_open(inheritable), "a failed listing falls back to the loop");
    let inheritable = copy_at(raw, high_fd(), false);
    close_without_range(&mut ListingRoom::new().expect("room"));
    assert!(!is_open(inheritable), "this process's own listing names it");
    let inheritable = copy_at(raw, high_fd(), false);
    close_inheritable(&mut ListingRoom::new().expect("room"));
    assert!(!is_open(inheritable) || closes_on_exec(inheritable), "nothing is inherited");
    assert!(is_open(kept));
}

/// In a fixture process, a direct launch's child closes every inheritable descriptor and keeps
/// those that close on exec.
#[test]
fn the_child_closes_every_inheritable_descriptor() {
    let (passed, output) = run_fixture("closing_fixture");
    assert!(passed, "{output}");
}

/// The child's setup, run in this fixture process, reports each step that fails: without a
/// terminal on 0 it cannot take one, and once it leads a session it cannot start another.
#[test]
#[ignore = "child fixture for the_child_setup_reports_where_it_stopped"]
fn setup_failure_fixture() {
    assert_started_by_parent();
    let argv_strings = [c_string(OsStr::new("/nonexistent/sonicterm-direct-exec")).expect("argv")];
    let argv = pointers(&argv_strings);
    let envp = pointers(&[]);
    let mut room = ListingRoom::new().expect("room");
    let error =
        // SAFETY: this fixture process may lose its handlers, session and descriptors.
        unsafe { child_setup(&mut room, &argv, &envp) };
    // Linux says ENOTTY for a non-terminal; macOS says ENODEV for /dev/null.
    let refused = [libc::ENOTTY, libc::ENODEV];
    assert!(
        error.raw_os_error().is_some_and(|code| refused.contains(&code)),
        "no terminal: {error}"
    );
    let error =
        // SAFETY: as above; the process already leads a session.
        unsafe { child_setup(&mut room, &argv, &envp) };
    assert_eq!(error.raw_os_error(), Some(libc::EPERM), "a session leader: {error}");
}

/// The child's setup with a terminal on 0 takes it, closes what it must, and returns the
/// `execve` error for a program that does not exist.
#[test]
#[ignore = "child fixture for the_child_setup_reports_where_it_stopped"]
fn setup_exec_fixture() {
    assert_started_by_parent();
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .expect("a PTY");
    let terminal = open_terminal(&*pair.master).expect("open the terminal");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&terminal);
    let result =
        // SAFETY: `dup2` puts the live terminal on 0, replacing this fixture's null stdin.
        unsafe { libc::dup2(raw, 0) };
    assert_eq!(result, 0);
    let argv_strings = [c_string(OsStr::new("/nonexistent/sonicterm-direct-exec")).expect("argv")];
    let argv = pointers(&argv_strings);
    let envp = pointers(&[]);
    let error =
        // SAFETY: this fixture process may lose its handlers, session and descriptors.
        unsafe { child_setup(&mut ListingRoom::new().expect("room"), &argv, &envp) };
    assert_eq!(error.kind(), io::ErrorKind::NotFound, "the exec failed: {error}");
    // The closing step may have closed the PTY's descriptors; they are not closed twice.
    std::mem::forget(terminal);
    std::mem::forget(pair);
}

/// Each failing step of the child's setup is reported by name, run in fixture processes.
#[test]
fn the_child_setup_reports_where_it_stopped() {
    for fixture in ["setup_failure_fixture", "setup_exec_fixture"] {
        let (passed, output) = run_fixture(fixture);
        assert!(passed, "{fixture}: {output}");
    }
}

/// A real master that reports no terminal name, as portable-pty's does on musl when `/proc` is
/// not mounted (its `ttyname_r` reads `/proc/self/fd`).
struct NamelessMaster(Box<dyn MasterPty + Send>);

impl MasterPty for NamelessMaster {
    fn resize(&self, size: portable_pty::PtySize) -> anyhow::Result<()> {
        self.0.resize(size)
    }

    fn get_size(&self) -> anyhow::Result<portable_pty::PtySize> {
        self.0.get_size()
    }

    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn std::io::Read + Send>> {
        self.0.try_clone_reader()
    }

    fn take_writer(&self) -> anyhow::Result<Box<dyn std::io::Write + Send>> {
        self.0.take_writer()
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        self.0.process_group_leader()
    }

    fn as_raw_fd(&self) -> Option<std::os::unix::io::RawFd> {
        self.0.as_raw_fd()
    }

    fn tty_name(&self) -> Option<std::path::PathBuf> {
        None
    }
}

/// The terminal end opens from the master without its name: on Linux through `TIOCGPTPEER` or
/// `ptsname_r`, neither of which reads `/proc`. It is the master's own terminal, and opening it
/// does not make it this process's controlling terminal.
#[cfg(target_os = "linux")]
#[test]
fn the_terminal_opens_without_its_name() {
    use std::io::{Read, Write};
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .expect("a PTY");
    let master = NamelessMaster(pair.master);
    let mut terminal = open_terminal(&master).expect("opened without a name");
    let fd = std::os::unix::io::AsRawFd::as_raw_fd(&terminal);
    let is_terminal =
        // SAFETY: `isatty` only reads `fd`'s type.
        unsafe { libc::isatty(fd) };
    assert_eq!(is_terminal, 1, "a terminal");
    let mut reader = master.try_clone_reader().expect("reader");
    terminal.write_all(b"peer\r\n").expect("write");
    let mut echoed = [0u8; 4];
    reader.read_exact(&mut echoed).expect("read through the master");
    assert_eq!(&echoed, b"peer", "the master's own terminal");
    assert!(pts_name(master.as_raw_fd().expect("fd")).is_some(), "ptsname_r names it");
}

/// Elsewhere the name comes from portable-pty, and a master without one is refused, not guessed.
#[cfg(not(target_os = "linux"))]
#[test]
fn a_master_without_a_name_is_refused_off_linux() {
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .expect("a PTY");
    assert!(open_terminal(&*pair.master).is_ok(), "a named master opens");
    let master = NamelessMaster(pair.master);
    assert!(open_terminal(&master).is_err(), "no name, no terminal");
}

/// Both open-files limits lowered below an inheritable descriptor, and every listing starved: the
/// last-resort loop, bounded by the kernel's maximum and not the limits, still closes it.
#[test]
#[ignore = "child fixture for a_descriptor_above_both_lowered_limits_is_closed"]
fn both_limits_lowered_fixture() {
    assert_started_by_parent();
    let root = tempfile::tempdir().expect("tempdir");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let high =
        // SAFETY: `dup2` copies the live `raw` onto 128, without close-on-exec.
        unsafe { libc::dup2(raw, 128) };
    assert_eq!(high, 128, "fd 128 exists");
    let lowered = libc::rlimit { rlim_cur: 64, rlim_max: 64 };
    let set =
        // SAFETY: `setrlimit` lowers only this fixture process's limits.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const lowered) };
    assert_eq!(set, 0, "both limits lowered to 64");
    let mut starved = ListingRoom::with_records(1).expect("room");
    #[cfg(target_os = "macos")]
    starved.open.truncate(1);
    close_without_range(&mut starved);
    assert!(!is_open(128), "the descriptor above both limits is closed");
}

/// With both the soft and hard open-files limits lowered, a descriptor above them is still closed
/// in the child.
#[test]
fn a_descriptor_above_both_lowered_limits_is_closed() {
    let (passed, output) = run_fixture("both_limits_lowered_fixture");
    assert!(passed, "{output}");
}

/// macOS: the process's own descriptor list names an inheritable descriptor, which closes, and
/// one that closes on exec stays; a list too small to hold them all is not trusted.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "child fixture for the_open_descriptor_list_closes_what_it_names"]
fn open_list_fixture() {
    assert_started_by_parent();
    let root = tempfile::tempdir().expect("tempdir");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let inheritable = copy_at(raw, high_fd(), false);
    let kept = copy_at(raw, high_fd() + 8, true);
    let mut small = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; 1];
    assert!(!close_open_list(&mut small), "a list that may be cut is not trusted");
    assert!(close_open_list(&mut ListingRoom::new().expect("room").open), "the whole list fit");
    assert!(!is_open(inheritable), "the listed inheritable descriptor closes");
    assert!(is_open(kept), "a descriptor that closes on exec stays");
}

/// macOS: the child closes what the process's own descriptor list names, run in a fixture process.
#[cfg(target_os = "macos")]
#[test]
fn the_open_descriptor_list_closes_what_it_names() {
    let (passed, output) = run_fixture("open_list_fixture");
    assert!(passed, "{output}");
}

/// Linux: the terminal also opens by the name `ptsname_r` gives for the master, the path taken
/// when `TIOCGPTPEER` is not there, with no name from portable-pty.
#[cfg(target_os = "linux")]
#[test]
fn the_terminal_opens_by_its_pts_name() {
    use std::io::{Read, Write};
    let pair = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .expect("a PTY");
    let master = NamelessMaster(pair.master);
    let name = terminal_name(&master).expect("ptsname_r names the terminal");
    let mut terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(&name)
        .expect("open by name");
    let mut reader = master.try_clone_reader().expect("reader");
    terminal.write_all(b"name\r\n").expect("write");
    let mut echoed = [0u8; 4];
    reader.read_exact(&mut echoed).expect("read through the master");
    assert_eq!(&echoed, b"name", "the master's own terminal");
}

/// Linux: the loop's bound is `fs.nr_open` exactly, as `sysctl` reports it, so a descriptor
/// above the 2^20 default on a host that raised it is still closed.
#[cfg(target_os = "linux")]
#[test]
fn the_linux_bound_follows_the_kernels_maximum() {
    let reported = std::process::Command::new("sysctl").args(["-n", "fs.nr_open"]).output();
    let Some(expected) = reported.ok().and_then(|output| {
        String::from_utf8_lossy(&output.stdout).trim().parse::<libc::c_int>().ok()
    }) else {
        // When: `sysctl` is not there to report it, there is no independent oracle.
        eprintln!("skipped: no sysctl");
        return;
    };
    assert_eq!(ListingRoom::new().expect("room").bound, expected);
}
