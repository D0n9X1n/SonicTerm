use super::*;
use crate::pty::{window_size, CommandSpawn, PtyHandle, ShellSpawnOpts};
use std::time::{Duration, Instant};

/// Write `body` to `path` with mode `mode`.
fn write_file(path: &Path, body: &[u8], mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).expect("write fixture");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod fixture");
}

/// This platform's native executable magic.
fn native_magic() -> &'static [u8] {
    if cfg!(target_os = "macos") {
        &[0xcf, 0xfa, 0xed, 0xfe]
    } else {
        b"\x7fELF"
    }
}

/// A file the resolver admits (native magic) but the kernel refuses with `ENOEXEC`, whose text a
/// shell would run, is reported through the real PTY path as a format error, and no shell runs:
/// the marker file a shell would create never appears.
#[test]
fn an_enoexec_file_is_reported_and_never_reaches_a_shell() {
    let root = tempfile::tempdir().expect("tempdir");
    let marker = root.path().join("marker");
    let program = root.path().join("fake-native");
    let mut body = native_magic().to_vec();
    body.extend_from_slice(format!("\ntouch {}\n", marker.display()).as_bytes());
    write_file(&program, &body, 0o755);
    let spawn = CommandSpawn {
        program: program.into_os_string(),
        args: Vec::new(),
        cwd: root.path().into(),
    };
    let error = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default())
        .err()
        .expect("the kernel refuses the format");
    assert_eq!(
        error.to_string(),
        "cannot run fake-native: the system cannot run this file's format, and no shell is used"
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(!marker.exists(), "no shell ran the file's text");
}

/// Run the sweep with `plan` in a forked child holding an inheritable descriptor at the top of
/// the range the hard limit allows, with the soft limit then lowered to that number, so the
/// descriptor sits above what can now be opened. Returns the child's exit code: 0 when the sweep
/// marked it close-on-exec, 1 when not, 2 when the sweep failed, and 3 to 6 when the setup itself
/// failed (raising, opening, lowering, or reading the flag).
fn sweep_marks_a_descriptor_above_a_lowered_limit(plan: SweepPlan) -> i32 {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let read =
        // SAFETY: `getrlimit` only fills the live local `limit`.
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
    assert_eq!(read, 0);
    // The top of the hard limit's range, capped so the walk stays short.
    let raised = limit.rlim_max.min(4096);
    assert!(raised >= 8, "a hard limit of {} leaves no room for the fixture", limit.rlim_max);
    let high = libc::c_int::try_from(raised - 1).expect("a descriptor number");
    // Lowered to the descriptor's own number, so it and everything above are past the limit while
    // every lower number stays free for the sweep's own descriptors.
    let lowered = raised - 1;
    let pid =
        // SAFETY: the child below calls only `setrlimit`, `dup2`, `fcntl`, the sweep (syscalls on
        // locals) and `_exit`, all async-signal-safe, and never returns into the test harness.
        unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        // The forked child: raise the limit, open the descriptor high, lower the limit, sweep.
        // SAFETY: this is the forked child; each call only changes this process's own table.
        unsafe {
            let raise = libc::rlimit { rlim_cur: raised, ..limit };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &raw const raise) != 0 {
                libc::_exit(3);
            }
            if libc::dup2(0, high) != high || libc::fcntl(high, libc::F_SETFD, 0) != 0 {
                libc::_exit(4);
            }
            let lower = libc::rlimit { rlim_cur: lowered, ..limit };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &raw const lower) != 0 {
                libc::_exit(5);
            }
            let swept = mark_inherited_cloexec(plan);
            let flags = libc::fcntl(high, libc::F_GETFD);
            let code = match swept {
                Err(_) => 2,
                Ok(()) if flags < 0 => 6,
                Ok(()) if flags & libc::FD_CLOEXEC != 0 => 0,
                Ok(()) => 1,
            };
            libc::_exit(code);
        }
    }
    let mut status = 0;
    let waited =
        // SAFETY: `waitpid` on the child just forked only fills the live local `status`.
        unsafe { libc::waitpid(pid, &raw mut status, 0) };
    assert_eq!(waited, pid);
    assert!(libc::WIFEXITED(status), "the child exited: {status}");
    libc::WEXITSTATUS(status)
}

/// The sweep reads the child's own table, so a descriptor opened above a limit that was lowered
/// afterwards is still marked; on Linux the `/proc/self/fd` listing covers it as well as
/// `close_range` does.
#[test]
fn the_sweep_marks_a_descriptor_above_a_lowered_limit() {
    assert_eq!(sweep_marks_a_descriptor_above_a_lowered_limit(SweepPlan::current()), 0);
    #[cfg(target_os = "linux")]
    {
        let listing = SweepPlan { try_close_range: false };
        assert_eq!(sweep_marks_a_descriptor_above_a_lowered_limit(listing), 0, "the listing");
    }
}

/// Only this process's own procfs descriptor table is accepted as a listing: a plain directory,
/// as an empty one mounted over `/proc/self/fd` would be, and a procfs directory that is no
/// descriptor table are refused.
#[cfg(target_os = "linux")]
#[test]
fn only_this_processs_own_table_is_accepted_as_a_listing() {
    use std::os::unix::fs::OpenOptionsExt;
    let open_directory = |path: &Path| {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)
            .expect("open the directory")
    };
    let own = open_directory(Path::new("/proc/self/fd"));
    assert!(listing_is_own_table(own.as_raw_fd()).is_ok(), "this process's own table");
    let root = tempfile::tempdir().expect("tempdir");
    let plain = open_directory(root.path());
    let refused =
        listing_is_own_table(plain.as_raw_fd()).err().and_then(|error| error.raw_os_error());
    assert_eq!(refused, Some(libc::ENOTSUP), "a directory off procfs");
    let process = open_directory(Path::new("/proc/self"));
    let refused =
        listing_is_own_table(process.as_raw_fd()).err().and_then(|error| error.raw_os_error());
    assert_eq!(refused, Some(libc::ENOTSUP), "a procfs directory that lists no descriptors");
}

/// Another process's descriptor table is refused even when that process holds its own table at
/// the very number the listing has here, the case where the listing's entry at its own number
/// leads back to the listing: a forked holder opens its `/proc/self/fd` at the number the parent's
/// listing of the holder's table got. The listing is opened while the parent still holds all four
/// control descriptors, so its number is none of them and the holder's `dup2` replaces none of its
/// own; the holder answers once more after the check, so the check ran against a live table.
#[cfg(target_os = "linux")]
#[test]
fn another_processs_table_is_refused_even_at_the_same_number() {
    let mut to_holder: [libc::c_int; 2] = [-1, -1];
    let mut to_parent: [libc::c_int; 2] = [-1, -1];
    let piped =
        // SAFETY: each `pipe2` writes two new descriptors into its two-element local, or fails.
        unsafe {
            libc::pipe2(to_holder.as_mut_ptr(), libc::O_CLOEXEC) == 0
                && libc::pipe2(to_parent.as_mut_ptr(), libc::O_CLOEXEC) == 0
        };
    assert!(piped, "pipes for the holder");
    let pid =
        // SAFETY: the holder below calls only `close`, `open`, `read`, `dup2`, `write` and `_exit`,
        // all async-signal-safe, and never returns into the test harness.
        unsafe { libc::fork() };
    assert!(pid >= 0, "fork failed");
    if pid == 0 {
        // The holder: take the number from the parent, hold its own table there, say so, then
        // answer the parent's request after its check, so it stays alive until then.
        // SAFETY: this is the forked holder; each call works only on its own descriptors.
        unsafe {
            libc::close(to_holder[1]);
            libc::close(to_parent[0]);
            let own = libc::open(c"/proc/self/fd".as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY);
            let mut number: libc::c_int = -1;
            let size = std::mem::size_of::<libc::c_int>();
            let got = libc::read(to_holder[0], (&raw mut number).cast(), size);
            if own < 0 || usize::try_from(got).ok() != Some(size) || libc::dup2(own, number) < 0 {
                libc::_exit(3);
            }
            let ready = 1_u8;
            libc::write(to_parent[1], (&raw const ready).cast(), 1);
            let mut request = 0_u8;
            if libc::read(to_holder[0], (&raw mut request).cast(), 1) != 1 || request != 2 {
                libc::_exit(4);
            }
            let answer = 3_u8;
            libc::write(to_parent[1], (&raw const answer).cast(), 1);
            libc::_exit(0);
        }
    }
    let path = std::ffi::CString::new(format!("/proc/{pid}/fd")).expect("a path");
    let (listing, ready) =
        // SAFETY: each call works only on descriptors this test owns or opens here; the listing is
        // opened before the unused pipe ends are closed, so it takes none of their numbers.
        unsafe {
            let listing =
                libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC);
            libc::close(to_holder[0]);
            libc::close(to_parent[1]);
            let size = std::mem::size_of::<libc::c_int>();
            libc::write(to_holder[1], (&raw const listing).cast(), size);
            let mut byte = 0_u8;
            (listing, libc::read(to_parent[0], (&raw mut byte).cast(), 1) == 1 && byte == 1)
        };
    assert!(ready && listing >= 0, "the holder took the listing's number");
    // The listing's entry at its own number leads back to it, so a self-reference proves nothing.
    let self_referenced = lists_descriptor(listing, listing).is_ok();
    let refused = listing_is_own_table(listing).err().and_then(|error| error.raw_os_error());
    let (alive, waited, status) =
        // SAFETY: each call works only on this test's own descriptors; `waitpid` on the holder
        // only fills the live local `status`.
        unsafe {
            let request = 2_u8;
            libc::write(to_holder[1], (&raw const request).cast(), 1);
            let mut answer = 0_u8;
            let alive = libc::read(to_parent[0], (&raw mut answer).cast(), 1) == 1 && answer == 3;
            libc::close(listing);
            libc::close(to_holder[1]);
            libc::close(to_parent[0]);
            let mut status = 0;
            let waited = libc::waitpid(pid, &raw mut status, 0);
            (alive, waited, status)
        };
    assert!(alive, "the holder was alive through the check");
    assert_eq!(waited, pid);
    assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "holder: {status}");
    assert!(self_referenced, "the listing names itself at its own number, the case under test");
    assert_eq!(refused, Some(libc::ENOTSUP), "another process's table is refused");
}

/// A descriptor number is written in decimal with its NUL, from zero to the largest `c_int`.
#[test]
fn a_descriptor_number_is_written_in_decimal() {
    let mut buffer = [0_u8; 12];
    assert_eq!(decimal_name(0, &mut buffer).to_bytes(), b"0");
    assert_eq!(decimal_name(4000, &mut buffer).to_bytes(), b"4000");
    assert_eq!(decimal_name(libc::c_int::MAX, &mut buffer).to_bytes(), b"2147483647");
}

/// The macOS walk refuses a table too large to walk rather than leave its top unread.
#[cfg(target_os = "macos")]
#[test]
fn the_macos_walk_refuses_a_table_above_its_limit() {
    assert_eq!(table_end_within_limit(4096).ok(), Some(4096));
    assert_eq!(table_end_within_limit(SWEEP_LIMIT).ok(), Some(1 << 20));
    let refused = table_end_within_limit(SWEEP_LIMIT + 1).err().map(|error| error.raw_os_error());
    assert_eq!(refused, Some(Some(libc::EOVERFLOW)));
    assert!(own_table_end().is_ok_and(|end| end > 2), "this process has a table");
}

/// One `linux_dirent64` record naming `name`, padded to eight bytes as the kernel writes it.
fn dirent_record(name: &[u8]) -> Vec<u8> {
    let length = (19 + name.len() + 1).next_multiple_of(8);
    let mut record = vec![0_u8; length];
    record[16..18].copy_from_slice(&u16::try_from(length).expect("short record").to_ne_bytes());
    record[19..19 + name.len()].copy_from_slice(name);
    record
}

/// The listing yields every descriptor number from 3 up, skips `.`, `..`, the standard streams and
/// any other name, and refuses a record whose length is cut off or leaves no room for a name.
#[test]
fn the_fd_listing_yields_descriptor_numbers_and_refuses_malformed_records() {
    let mut records = Vec::new();
    for name in [&b"."[..], b"..", b"0", b"2", b"3", b"17", b"4000", b"x1", b"99999999999"] {
        records.extend(dirent_record(name));
    }
    let mut seen = Vec::new();
    for_each_listed(&records, |descriptor| {
        seen.push(descriptor);
        Ok(())
    })
    .expect("well-formed records");
    assert_eq!(seen, vec![3, 17, 4000]);
    let mut cut = dirent_record(b"5");
    cut.truncate(cut.len() - 1);
    let eio = |result: io::Result<()>| result.err().and_then(|error| error.raw_os_error());
    assert_eq!(eio(for_each_listed(&cut, |_| Ok(()))), Some(libc::EIO), "a cut record");
    let mut short = dirent_record(b"5");
    short[16..18].copy_from_slice(&8_u16.to_ne_bytes());
    assert_eq!(eio(for_each_listed(&short, |_| Ok(()))), Some(libc::EIO), "no room for a name");
    assert_eq!(eio(for_each_listed(&short[..10], |_| Ok(()))), Some(libc::EIO), "no length");
    let refused = for_each_listed(&dirent_record(b"9"), |_| Err(io::Error::from_raw_os_error(1)));
    assert_eq!(eio(refused), Some(1), "a failure to mark stops the listing");
    assert_eq!(descriptor_number(b""), None);
}

/// Marking an open descriptor sets close-on-exec, one already marked is left alone, and a free
/// number is passed over.
#[test]
fn marking_sets_close_on_exec_and_passes_over_a_free_number() {
    let file = tempfile::tempfile().expect("a file");
    let descriptor = file.as_raw_fd();
    let cleared =
        // SAFETY: clearing `FD_CLOEXEC` on a descriptor this test owns only changes its flags.
        unsafe { libc::fcntl(descriptor, libc::F_SETFD, 0) };
    assert_eq!(cleared, 0);
    let marked =
        // SAFETY: marking a descriptor this test owns only sets its flags.
        unsafe { mark_cloexec(descriptor) };
    marked.expect("marked");
    let flags =
        // SAFETY: `F_GETFD` only reads the flags of a descriptor this test owns.
        unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
    assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
    let again =
        // SAFETY: as above; a second mark changes nothing.
        unsafe { mark_cloexec(descriptor) };
    again.expect("already marked");
    let free = libc::c_int::MAX - 1;
    let passed =
        // SAFETY: `free` names no descriptor, so marking it only fails with `EBADF`.
        unsafe { mark_cloexec(free) };
    passed.expect("a free number is passed over");
}

/// The direct launch's PTY resizes through the master and reads the size back, names its slave
/// from the master alone, and is created with both ends close-on-exec.
#[test]
fn the_direct_master_resizes_and_reports_its_size() {
    let pty = DirectPty::open(window_size(80, 24, (0, 0))).expect("open the pair");
    for descriptor in [pty.master.as_raw_fd(), pty.slave.as_raw_fd()] {
        let flags =
            // SAFETY: `F_GETFD` only reads the flags of a descriptor the pair owns.
            unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
        assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0, "created close-on-exec");
    }
    let master = pty.into_master();
    let size = PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 };
    master.resize(size).expect("resize");
    let read = master.get_size().expect("size");
    assert_eq!((read.rows, read.cols), (30, 100));
    assert!(master.as_raw_fd().is_some());
    let name = master.tty_name().expect("the slave's name");
    assert!(name.starts_with("/dev/"), "{name:?}");
    assert!(master.take_writer().is_err(), "input goes through the silent duplicate");
}

/// Run `script` through `/bin/sh -c` as a direct launch with `env_extra`, and return what it wrote
/// to `out` in `root`, within a fixed bound. The shell here is the program the user named.
fn run_and_read(script: &str, extra_env: Vec<(String, String)>) -> String {
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!("{script} > '{}.partial' && mv '{0}.partial' '{0}'", out.display()).into(),
        ],
        cwd: root.path().into(),
    };
    let opts = ShellSpawnOpts { extra_env, ..ShellSpawnOpts::default() };
    let pty = PtyHandle::spawn_command(&spawn, 80, 24, &opts).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        while pty.out_rx.try_recv().is_ok() {}
        if let Ok(text) = std::fs::read_to_string(&out) {
            // When: the record exists, the child finished its atomic rename.
            return text;
        }
        assert!(Instant::now() < deadline, "the child wrote no record in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// When a direct launch's program exits, its output channel ends while the handle is still alive.
/// On Linux the master reads end of file only once no slave descriptor remains, so SonicTerm must
/// hold none after the spawn; macOS also revokes the terminal when its session leader exits.
#[test]
fn the_output_ends_when_the_program_exits_with_the_handle_alive() {
    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "printf done".into()],
        cwd: root.path().into(),
    };
    let pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("spawn");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut output = Vec::new();
    loop {
        match pty.out_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => output.extend_from_slice(&chunk),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                assert!(Instant::now() < deadline, "the output never ended: {output:?}");
            }
        }
    }
    assert!(String::from_utf8_lossy(&output).contains("done"), "{output:?}");
    let probe = pty.child_exit_probe();
    let exited = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        probe.has_exited().unwrap_or(false)
    });
    assert!(exited, "the exit is observed");
    drop(pty);
}

/// The child's environment comes from one snapshot with the terminal rules on top: a value that is
/// not UTF-8 reaches it byte for byte, `TERM` is set, the inherited shell token is removed and
/// `extra_env` is applied; `SHELL` is kept when inherited.
#[test]
fn the_environment_keeps_non_utf8_values_and_applies_the_rules() {
    let mut env = ChildEnvironment::default();
    let raw = std::ffi::OsString::from_vec(b"caf\xe9".to_vec());
    env.vars.push(("SONICTERM_TEST_RAW".into(), raw.clone()));
    env.vars.push((crate::pty::SHELL_TOKEN_ENV.into(), "inherited".into()));
    env.vars.push(("SHELL".into(), "/bin/inherited-shell".into()));
    env.default_shell(|| "/bin/default-shell".into());
    crate::pty::apply_child_pty_env(&mut env, "SonicTerm");
    crate::pty::apply_extra_env(&mut env, &[("SONICTERM_PANE_ID".into(), "7".into())]);
    assert_eq!(env.get_env("SONICTERM_TEST_RAW"), Some(raw.as_os_str()));
    assert_eq!(env.get_env("TERM").and_then(OsStr::to_str), Some("xterm-256color"));
    assert_eq!(env.get_env(crate::pty::SHELL_TOKEN_ENV), None);
    assert_eq!(env.get_env("SONICTERM_PANE_ID").and_then(OsStr::to_str), Some("7"));
    assert_eq!(env.get_env("SHELL").and_then(OsStr::to_str), Some("/bin/inherited-shell"));
    let mut bare = ChildEnvironment::default();
    bare.default_shell(|| "/bin/default-shell".into());
    assert_eq!(bare.get_env("SHELL").and_then(OsStr::to_str), Some("/bin/default-shell"));
}

/// The launched program sees the environment the snapshot built: `TERM` and the pane's extra
/// variables reach it through the real PTY path.
#[test]
fn the_child_receives_the_built_environment() {
    let said = run_and_read(
        "printf '%s|%s' \"$TERM\" \"$SONICTERM_TEST_EXTRA\"",
        vec![("SONICTERM_TEST_EXTRA".into(), "extra-value".into())],
    );
    assert_eq!(said, "xterm-256color|extra-value");
}

use crate::pty::ChildEnv;
use std::os::unix::ffi::OsStringExt;

/// The environment variable that turns [`child_setup_probe`] on and names the file it reports to.
const PROBE_REPORT_ENV: &str = "SONICTERM_CHILD_SETUP_PROBE_REPORT";

/// Probe mode, run only by [`the_child_setup_leads_a_session_owns_the_terminal_and_returns_the_exec_error`]
/// in a copy of this test binary: run the whole child setup in this process on a file the kernel
/// refuses, so every step runs and `execve` returns, then report what the process became. The
/// setup moves the terminal onto stdin, stdout and stderr, so the report goes to a file.
#[test]
#[ignore = "run by its parent test in a separate process"]
fn child_setup_probe() {
    let Some(report) = std::env::var_os(PROBE_REPORT_ENV) else {
        // When: `PROBE_REPORT_ENV` is unset, this is an ordinary run with nothing to probe.
        return;
    };
    let root = tempfile::tempdir().expect("tempdir");
    let program = root.path().join("refused");
    let mut body = native_magic().to_vec();
    body.extend_from_slice(b"\nnot a program\n");
    write_file(&program, &body, 0o755);
    let held = tempfile::tempfile().expect("a held file");
    let cleared =
        // SAFETY: clearing `FD_CLOEXEC` on a descriptor this probe owns only changes its flags.
        unsafe { libc::fcntl(held.as_raw_fd(), libc::F_SETFD, 0) };
    assert_eq!(cleared, 0);
    let try_close_range = std::env::var_os("SONICTERM_CHILD_SETUP_PROBE_LISTING").is_none();
    let plan = SweepPlan { try_close_range };
    let pty = DirectPty::open(window_size(80, 24, (0, 0))).expect("open the pair");
    let exec = ExecArgs::new(&program, &[], &ChildEnvironment::default()).expect("exec args");
    let error =
        // SAFETY: this process exists only to run the setup; it keeps the pair open throughout,
        // and nothing else in it needs the signals, session or descriptors the setup changes.
        unsafe { child_setup(pty.slave.as_raw_fd(), plan, &exec) };
    let (session, own_group, foreground, held_flags) =
        // SAFETY: each call only reads ids or flags of this process and its descriptors.
        unsafe {
            (
                libc::getsid(0),
                libc::getpgrp(),
                libc::tcgetpgrp(0),
                libc::fcntl(held.as_raw_fd(), libc::F_GETFD),
            )
        };
    let line = format!(
        "error={} leader={} terminal={} held_cloexec={}\n",
        error.raw_os_error().unwrap_or(-1),
        session == std::process::id() as libc::pid_t,
        foreground == own_group,
        held_flags >= 0 && held_flags & libc::FD_CLOEXEC != 0,
    );
    std::fs::write(report, line).expect("write the report");
    // Closing the master would hang up this session's terminal, and the setup reset `SIGHUP` to
    // its default, so the pair stays open until the process exits.
    std::mem::forget(pty);
}

/// Run [`child_setup_probe`] in a copy of this test binary, with the `/proc/self/fd` listing in
/// place of `close_range` when `listing`, and return its report line.
fn run_child_setup_probe(listing: bool) -> String {
    let root = tempfile::tempdir().expect("tempdir");
    let report = root.path().join("report");
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .args(["--exact", "pty::pty_direct::pty_direct_tests::child_setup_probe"])
        .args(["--ignored", "--test-threads", "1"])
        .env(PROBE_REPORT_ENV, &report)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if listing {
        command.env("SONICTERM_CHILD_SETUP_PROBE_LISTING", "1");
    }
    let status = command.status().expect("run the probe");
    assert!(status.success(), "the probe failed: {status}");
    std::fs::read_to_string(&report).expect("the probe's report")
}

/// The child setup makes its process a session leader whose controlling terminal is the held
/// slave, marks an inheritable descriptor close-on-exec, and, when `execve` refuses the file,
/// returns that error rather than running anything else.
#[test]
fn the_child_setup_leads_a_session_owns_the_terminal_and_returns_the_exec_error() {
    let expected = format!("error={} leader=true terminal=true held_cloexec=true\n", libc::ENOEXEC);
    assert_eq!(run_child_setup_probe(false), expected);
    #[cfg(target_os = "linux")]
    assert_eq!(run_child_setup_probe(true), expected, "with the listing in place of close_range");
}

/// The master names the terminal's foreground process group once the launched program, as session
/// leader, owns the terminal, and none while nothing does.
#[test]
fn the_master_reports_the_foreground_group_of_its_session() {
    let idle = DirectPty::open(window_size(80, 24, (0, 0))).expect("open the pair").into_master();
    assert_eq!(idle.process_group_leader(), None, "no session owns the terminal");
    let pty = DirectPty::open(window_size(80, 24, (0, 0))).expect("open the pair");
    let root = tempfile::tempdir().expect("tempdir");
    let mut child = spawn_direct(
        &pty,
        Path::new("/bin/sh"),
        &["-c".into(), "sleep 5".into()],
        root.path(),
        &ChildEnvironment::default(),
        SweepPlan::current(),
    )
    .expect("spawn");
    let master = pty.into_master();
    let pid = libc::pid_t::try_from(child.id()).expect("a pid");
    let leader = (0..250).find_map(|_| {
        std::thread::sleep(Duration::from_millis(20));
        master.process_group_leader().filter(|leader| *leader == pid)
    });
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(leader, Some(pid), "the launched program leads the foreground group");
}

/// The reader turns `EIO`, which a master reads once every slave descriptor is closed, into end
/// of file, and passes other results through.
#[test]
fn the_master_reader_ends_at_eio_and_passes_data_through() {
    let pty = DirectPty::open(window_size(80, 24, (0, 0))).expect("open the pair");
    let mut slave = std::fs::File::from(pty.slave.try_clone().expect("a slave copy"));
    let master = pty.into_master();
    let mut reader = master.try_clone_reader().expect("a reader");
    slave.write_all(b"ping").expect("write through the slave");
    let mut buffer = [0_u8; 64];
    let read = reader.read(&mut buffer).expect("data");
    assert!(String::from_utf8_lossy(&buffer[..read]).contains("ping"));
    drop(slave);
    let mut ended = false;
    for _ in 0..50 {
        // When: the read returns 0, the closed slave was reported as end of file.
        if reader.read(&mut buffer).expect("EIO becomes end of file") == 0 {
            ended = true;
            break;
        }
    }
    assert!(ended, "the master reads end of file once no slave is open");
}

/// Calls on a descriptor that is no terminal fail with the system's error instead of reporting a
/// size or applying one, and the slave's name cannot be read from it.
#[test]
fn a_master_that_is_no_terminal_reports_errors() {
    let file = tempfile::tempfile().expect("a file");
    let master = DirectMaster { master: OwnedFd::from(file) };
    let size = PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 };
    assert!(master.resize(size).is_err(), "no terminal to resize");
    assert!(master.get_size().is_err(), "no terminal size to read");
    assert_eq!(master.tty_name(), None);
    assert_eq!(master.process_group_leader(), None);
}

/// An argument, program path or environment entry with an interior NUL cannot reach `execve`, so
/// building the child's arrays refuses it before any fork.
#[test]
fn exec_args_refuse_an_interior_nul() {
    let invalid = |result: io::Result<ExecArgs>| {
        result.err().map(|error| error.kind()) == Some(io::ErrorKind::InvalidInput)
    };
    let env = ChildEnvironment::default();
    assert!(invalid(ExecArgs::new(Path::new("/bin/sh"), &["a\0b".into()], &env)));
    assert!(invalid(ExecArgs::new(Path::new("/bin/s\0h"), &[], &env)));
    let mut nul_env = ChildEnvironment::default();
    nul_env.vars.push(("NAME".into(), "va\0lue".into()));
    assert!(invalid(ExecArgs::new(Path::new("/bin/sh"), &[], &nul_env)));
    let built = ExecArgs::new(Path::new("/bin/sh"), &["-c".into()], &env).expect("valid");
    assert_eq!(built.argv.len(), 3, "the program, one argument and the null end");
    assert_eq!(built.envp.len(), 1, "only the null end");
}

/// A program that cannot be built into exec arrays is reported through `spawn_direct` before
/// anything is forked.
#[test]
fn spawn_direct_reports_an_unbuildable_program_without_forking() {
    let pty = DirectPty::open(window_size(80, 24, (0, 0))).expect("open the pair");
    let root = tempfile::tempdir().expect("tempdir");
    let result = spawn_direct(
        &pty,
        Path::new("/bin/sh"),
        &["a\0b".into()],
        root.path(),
        &ChildEnvironment::default(),
        SweepPlan::current(),
    );
    assert_eq!(result.err().map(|error| error.kind()), Some(io::ErrorKind::InvalidInput));
}

/// Configured shell arguments reach the shell one by one as they were written: no other shell
/// splits, expands or unquotes them. A direct launch runs its own program and never sees them.
#[test]
fn shell_args_reach_the_shell_unchanged_and_no_direct_launch() {
    let read_all = |pty: &PtyHandle| {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut output = Vec::new();
        loop {
            match pty.out_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(chunk) => output.extend_from_slice(&chunk),
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    assert!(Instant::now() < deadline, "the output never ended: {output:?}");
                }
            }
        }
        String::from_utf8_lossy(&output).into_owned()
    };
    let shell_args = ["-c", "printf '<%s>' \"$@\"", "sh", "a b", "$HOME; echo no", "\"q\" 'r'", ""]
        .map(String::from)
        .to_vec();
    let opts =
        ShellSpawnOpts { shell: Some("/bin/sh".into()), shell_args, ..ShellSpawnOpts::default() };
    let shell = PtyHandle::spawn_default_shell(120, 24, opts.clone()).expect("spawn the shell");
    assert_eq!(read_all(&shell), "<a b><$HOME; echo no><\"q\" 'r'><>");

    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "printf '%s' \"$#\"".into()],
        cwd: root.path().into(),
    };
    let direct = PtyHandle::spawn_command(&spawn, 80, 24, &opts).expect("spawn the command");
    assert_eq!(read_all(&direct), "0");
}
