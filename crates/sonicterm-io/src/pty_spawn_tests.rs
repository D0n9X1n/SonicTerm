use super::*;
#[cfg(unix)]
use crate::self_spawn::SelfSpawnedPty;
use crate::source_scan::code_only;

#[test]
fn explicit_child_cwd_overrides_home() {
    let explicit = std::env::temp_dir();
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, Some(&explicit), Some(Path::new("/home/fallback")));
    assert_eq!(builder.get_cwd().map(Path::new), Some(explicit.as_path()));
}

#[test]
fn child_cwd_uses_home_only_without_an_override() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, None, Some(Path::new("/home/fallback")));
    assert_eq!(builder.get_cwd().map(Path::new), Some(Path::new("/home/fallback")));
}

#[test]
fn child_cwd_remains_unset_without_override_or_home() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, None, None);
    assert_eq!(builder.get_cwd(), None);
}

/// An empty home is no home: the child keeps the app's cwd rather than getting cwd "".
#[test]
fn an_empty_home_sets_no_child_cwd() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, None, Some(Path::new("")));
    assert_eq!(builder.get_cwd(), None);
}

/// The shell's home is `HOME` when set and not empty, else the passwd home, which an empty
/// record cannot turn into cwd "".
#[test]
fn the_home_fallback_skips_an_empty_home() {
    let passwd = || Some(PathBuf::from("/home/account"));
    let set = home_fallback_from(Some("/home/set".into()), || panic!("HOME is used"));
    assert_eq!(set, Some(PathBuf::from("/home/set")));
    assert_eq!(home_fallback_from(Some("".into()), passwd), Some(PathBuf::from("/home/account")));
    assert_eq!(home_fallback_from(None, passwd), Some(PathBuf::from("/home/account")));
    assert_eq!(home_fallback_from(Some("".into()), || Some(PathBuf::new())), None);
    assert_eq!(home_fallback_from(None, || None), None);
}

#[test]
fn unusable_explicit_child_cwd_falls_back_to_home() {
    let missing = std::env::temp_dir().join(format!(
        "sonicterm-missing-cwd-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&missing);
    let mut builder = CommandBuilder::new("sh");

    apply_child_cwd(&mut builder, Some(&missing), Some(Path::new("/home/fallback")));

    assert_eq!(builder.get_cwd().map(Path::new), Some(Path::new("/home/fallback")));
}

/// A command whose program cannot be resolved fails with a typed error and starts no process or shell.
#[test]
fn spawn_command_failure_starts_nothing() {
    let cwd = std::env::temp_dir();
    let spawn = CommandSpawn {
        program: std::ffi::OsString::from("sonicterm-no-such-program-for-tests"),
        args: vec![std::ffi::OsString::from("secret-argument-value")],
        cwd,
    };
    let error = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default())
        .err()
        .expect("missing program must fail");
    assert!(matches!(error, CommandSpawnError::NotFound { .. }), "{error:?}");
    assert!(!error.to_string().contains("secret-argument-value"));
}

/// A missing cwd fails the spawn instead of starting the program in a home directory.
#[test]
fn spawn_command_with_missing_cwd_fails() {
    let root = tempfile::tempdir().expect("tempdir");
    let gone = root.path().join("gone");
    #[cfg(unix)]
    let program = "/bin/sh";
    #[cfg(windows)]
    let program = "cmd.exe";
    let spawn = CommandSpawn { program: program.into(), args: Vec::new(), cwd: gone };
    let error = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default())
        .err()
        .expect("missing cwd must fail");
    assert!(matches!(error, CommandSpawnError::InvalidCwd { .. }), "{error:?}");
}

/// A native spawn failure is mapped to a fixed reason; the lower layer's path text is not forwarded.
#[test]
fn spawn_errors_are_sanitized() {
    let native = anyhow::Error::new(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "Unable to spawn /secret/dir/tool",
    ));
    let error = sanitize_spawn_error(std::ffi::OsStr::new("/secret/dir/tool"), &native);
    assert_eq!(error.to_string(), "cannot run tool: permission denied");
}

/// Files the kernel refuses with `ENOEXEC` fail the spawn and never run through `/bin/sh`, as
/// libc's `execvp` would run them: a `#!` line with no newline, and one longer than the kernel
/// reads whose next line a shell would run.
#[cfg(unix)]
#[test]
fn a_file_the_kernel_refuses_never_runs_in_a_shell() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let marker = root.path().join("a-shell-ran");
    let unterminated = root.path().join("unterminated");
    std::fs::write(&unterminated, b"#!/usr/bin/false").expect("write");
    let long = root.path().join("long");
    let line = format!("#!/{}\ntouch '{}'\n", "x".repeat(700), marker.display());
    std::fs::write(&long, line).expect("write");
    for file in [&unterminated, &long] {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let spawn = CommandSpawn {
            program: file.clone().into_os_string(),
            args: Vec::new(),
            cwd: root.path().to_path_buf(),
        };
        let result = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
        if cfg!(target_os = "macos") || file == &long {
            // macOS refuses both files; every system refuses the overlong line.
            assert!(result.is_err(), "{}: the spawn reports the refusal", file.display());
            continue;
        }
        // Linux runs an unterminated `#!` line's interpreter directly: `false` exits 1, while a
        // shell reading the line as a comment would exit 0.
        let pty = result.expect("Linux runs the interpreter");
        let probe = pty.child_exit_probe();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !probe.has_exited().unwrap_or(false) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(probe.exit_status(), Some(PaneExitStatus::Code(1)), "false ran, not a shell");
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!marker.exists(), "no shell ran the file");
}

/// A direct launch gets the app's environment byte for byte, including a value that is not
/// UTF-8, and never takes the terminal from the app.
#[cfg(unix)]
#[test]
fn a_direct_launch_keeps_raw_environment_values() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    let script = root.path().join("script");
    let body =
        format!("#!/bin/sh\nprintf '%s' \"$SONICTERM_RAW_ENV_TEST\" > '{}'\n", out.display());
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let raw = std::ffi::OsStr::from_bytes(b"a\xffb");
    std::env::set_var("SONICTERM_RAW_ENV_TEST", raw);
    let spawn = CommandSpawn {
        program: script.into_os_string(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    // The app's environment loses the variable after the launch copied it, as another thread
    // could make it; the program still gets the copy.
    crate::pty::pty_direct_exec::AT_START.with_borrow_mut(|hook| {
        *hook = Some(Box::new(|| std::env::remove_var("SONICTERM_RAW_ENV_TEST")));
    });
    let result = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    crate::pty::pty_direct_exec::AT_START.with_borrow_mut(|hook| *hook = None);
    std::env::remove_var("SONICTERM_RAW_ENV_TEST");
    let _pty = result.expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(std::fs::read(&out).expect("written"), b"a\xffb");
}

/// A descriptor opened without close-on-exec just before the fork, as another thread may open
/// one at any moment, is still not inherited: the child finds what to close after the fork.
#[cfg(unix)]
#[test]
fn a_descriptor_opened_just_before_the_fork_is_not_inherited() {
    let root = tempfile::tempdir().expect("tempdir");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let late = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(-1));
    let made = late.clone();
    crate::pty::pty_direct_exec::BEFORE_FORK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || {
            let copy =
                // SAFETY: `F_DUPFD` copies the live `raw` to the lowest free number from 100,
                // without close-on-exec; the copy is closed below.
                unsafe { libc::fcntl(raw, libc::F_DUPFD, 100) };
            made.store(copy, std::sync::atomic::Ordering::Relaxed);
        }));
    });
    let state =
        launch_reporting_descriptor(&root, || late.load(std::sync::atomic::Ordering::Relaxed));
    crate::pty::pty_direct_exec::BEFORE_FORK.with_borrow_mut(|hook| *hook = None);
    let late = late.load(std::sync::atomic::Ordering::Relaxed);
    assert!(late >= 100, "the hook made an inheritable descriptor");
    // SAFETY: `late` was made by the hook above and is closed once here.
    unsafe {
        libc::close(late);
    }
    assert_eq!(state, "closed");
}

/// A descriptor above the soft open-files limit, which lowering the limit leaves open, is not
/// inherited either: what to close is never bounded by the limit.
#[cfg(unix)]
#[test]
#[ignore = "child fixture for a_descriptor_above_a_lowered_limit_is_not_inherited"]
fn above_lowered_limit_fixture() {
    assert!(std::env::var_os("SONICTERM_LOWERED_LIMIT").is_some(), "started by the parent");
    let root = tempfile::tempdir().expect("tempdir");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let high =
        // SAFETY: `dup2` copies the live `raw` onto 128, without close-on-exec.
        unsafe { libc::dup2(raw, 128) };
    assert_eq!(high, 128, "fd 128 exists");
    let flags =
        // SAFETY: `fcntl(F_GETFD)` only reads fd 128's flags.
        unsafe { libc::fcntl(128, libc::F_GETFD) };
    assert_eq!(flags & libc::FD_CLOEXEC, 0, "fd 128 is inheritable");
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let read =
        // SAFETY: `getrlimit` writes only `limit`.
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
    assert_eq!(read, 0);
    limit.rlim_cur = 64;
    let lowered =
        // SAFETY: `setrlimit` lowers only this fixture process's soft limit.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) };
    assert_eq!(lowered, 0);
    assert_eq!(launch_reporting_descriptor(&root, || 128), "closed");
}

/// A descriptor above a lowered open-files limit is not inherited by a directly launched program.
#[cfg(unix)]
#[test]
fn a_descriptor_above_a_lowered_limit_is_not_inherited() {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::above_lowered_limit_fixture",
            "--ignored",
            "--nocapture",
        ])
        .env("SONICTERM_LOWERED_LIMIT", "1")
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && text.contains("1 passed"), "{text}{errors}");
}

/// Launch a script in `root` that reports whether descriptor `fd()` (read at script-writing
/// time, after the launch's hook ran) is open in the program: "open" or "closed".
#[cfg(unix)]
fn launch_reporting_descriptor(root: &tempfile::TempDir, fd: impl Fn() -> libc::c_int) -> String {
    use std::os::unix::fs::PermissionsExt;
    let out = root.path().join("descriptor-state");
    let script = root.path().join("report-descriptor");
    // The script reads which descriptor to look for from a file written after the launch.
    let which = root.path().join("which-descriptor");
    let body = format!(
        "#!/bin/sh\nwhile [ ! -s '{which}' ]; do sleep 0.01; done\nfd=$(cat '{which}')\nif [ -e /dev/fd/$fd ]; then echo open; else echo closed; fi > '{out}'\n",
        which = which.display(),
        out = out.display()
    );
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let spawn = CommandSpawn {
        program: script.into_os_string(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    let pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    std::fs::write(&which, fd().to_string()).expect("write");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    drop(pty);
    std::fs::read_to_string(&out).expect("written").trim().to_owned()
}

/// Opening the PTY for a direct launch never makes it the app's controlling terminal: a session
/// leader without one keeps none, and its native child, which opens no terminal itself, has the
/// PTY as its controlling terminal and is in its foreground group.
#[cfg(unix)]
#[test]
#[ignore = "child fixture for a_direct_launch_leaves_the_app_without_a_terminal"]
fn detached_direct_launch_fixture() {
    assert!(std::env::var_os("SONICTERM_DETACHED_LAUNCH").is_some(), "started by the parent");
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    std::env::set_var("SONICTERM_CTTY_PROBE_OUT", &out);
    let spawn = CommandSpawn {
        program: std::env::current_exe().expect("test binary").into_os_string(),
        args: [
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::ctty_probe_fixture",
            "--ignored",
            "--test-threads=1",
        ]
        .map(std::ffi::OsString::from)
        .into(),
        cwd: root.path().to_path_buf(),
    };
    let pty =
        SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !out.exists() && std::time::Instant::now() < deadline {
        while pty.out_rx.try_recv().is_ok() {}
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pty.finish(std::time::Duration::from_secs(20));
    assert!(out.with_extension("exited").exists(), "the probe finished its exit work first");
    let facts = std::fs::read_to_string(&out).expect("the probe wrote its facts");
    assert_eq!(facts, "ctty fg", "the child's controlling terminal is the PTY");
    let own = std::fs::OpenOptions::new().read(true).open("/dev/tty");
    assert!(own.is_err(), "the app still has no controlling terminal");
}

/// Probe run as a direct launch: whether it has a controlling terminal and leads its foreground
/// group, without ever opening a terminal device that could make one.
#[cfg(unix)]
#[test]
#[ignore = "probe started by detached_direct_launch_fixture"]
fn ctty_probe_fixture() {
    let Some(out) = std::env::var_os("SONICTERM_CTTY_PROBE_OUT") else {
        // When: `SONICTERM_CTTY_PROBE_OUT` is unset, the probe was not started by its fixture.
        return;
    };
    // `/dev/tty` opens only for a process that already has a controlling terminal.
    let ctty = std::fs::OpenOptions::new().read(true).open("/dev/tty").is_ok();
    let foreground =
        // SAFETY: `tcgetpgrp` and `getpgrp` only read process state.
        unsafe { libc::tcgetpgrp(0) == libc::getpgrp() };
    let facts =
        format!("{} {}", if ctty { "ctty" } else { "none" }, if foreground { "fg" } else { "bg" });
    let partial = std::path::PathBuf::from(&out).with_extension("partial");
    std::fs::write(&partial, facts).expect("write");
    std::fs::rename(&partial, &out).expect("publish");
    write_exit_marker(std::path::Path::new(&out));
}

/// A direct launch from an app with no controlling terminal gives the program the new PTY and
/// leaves the app without one.
#[cfg(unix)]
#[test]
fn a_direct_launch_leaves_the_app_without_a_terminal() {
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .args([
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::detached_direct_launch_fixture",
            "--ignored",
            "--nocapture",
        ])
        .env("SONICTERM_DETACHED_LAUNCH", "1")
        .stdin(std::process::Stdio::null());
    // SAFETY: `setsid` in the forked child makes it a session leader with no terminal.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                // When: `setsid` fails, the fixture cannot start detached.
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().expect("run the fixture");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && text.contains("1 passed"), "{text}");
}

/// A `#!` script still runs directly, with exactly its argv, in its folder.
#[cfg(unix)]
#[test]
fn a_script_runs_directly_with_its_argv_and_folder() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    let script = root.path().join("script");
    let body = format!(
        "#!/bin/sh\nprintf '%s|%s|%s|%s' \"$0\" \"$1\" \"$(pwd -P)\" \"$TERM\" > '{}'\n",
        out.display()
    );
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let cwd = root.path().canonicalize().expect("canonical");
    let spawn = CommandSpawn {
        program: script.clone().into_os_string(),
        args: vec!["a b".into()],
        cwd: cwd.clone(),
    };
    let _pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let text = std::fs::read_to_string(&out).expect("the script wrote its facts");
    assert_eq!(text, format!("{}|a b|{}|xterm-256color", script.display(), cwd.display()));
}

/// A descriptor the app holds without close-on-exec is not inherited by a direct launch, as it
/// is not by a shell.
#[cfg(unix)]
#[test]
fn a_direct_launch_inherits_no_stray_descriptor() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    // A high number, past any fixed scan, below this process's limit.
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let read =
        // SAFETY: `getrlimit` writes only `limit`.
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
    assert_eq!(read, 0);
    let high = libc::c_int::try_from(limit.rlim_cur.min(100_000)).unwrap_or(1024) / 4 * 3;
    // A descriptor of this process that the test must not touch: a sentinel on a file of its own,
    // not the folder the copy below refers to, at the number a `dup2` onto `high` would take.
    let sentinel_path = root.path().join("sentinel");
    std::fs::write(&sentinel_path, b"mine").expect("write the sentinel");
    let sentinel_file = std::fs::File::open(&sentinel_path).expect("open the sentinel");
    let sentinel_raw = std::os::unix::io::AsRawFd::as_raw_fd(&sentinel_file);
    let sentinel =
        // SAFETY: `F_DUPFD` copies the live descriptor to a new number of its own; it is closed below.
        unsafe { libc::fcntl(sentinel_raw, libc::F_DUPFD, high) };
    assert!(sentinel >= high, "a sentinel from {high}");
    let identity = |fd: libc::c_int| {
        let mut status: libc::stat =
            // SAFETY: a zeroed `stat` is writable output storage for `fstat`.
            unsafe { std::mem::zeroed() };
        let read =
            // SAFETY: `fstat` writes only `status`.
            unsafe { libc::fstat(fd, &raw mut status) };
        (read == 0).then_some((status.st_dev, status.st_ino))
    };
    let before = identity(sentinel);
    // The kernel picks the lowest free number from `high`, so no descriptor another test owns is
    // replaced; `dup2` onto a fixed number would close one silently.
    let stray =
        // SAFETY: `F_DUPFD` copies the live descriptor `raw` to a new number of its own, without
        // close-on-exec; it is closed below.
        unsafe { libc::fcntl(raw, libc::F_DUPFD, high) };
    assert!(stray >= high, "a descriptor without close-on-exec from {high}");
    let out = root.path().join("out");
    let script = root.path().join("script");
    let body = format!(
        "#!/bin/sh\nif [ -e /dev/fd/{stray} ]; then echo open; else echo closed; fi > '{}'\n",
        out.display()
    );
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let spawn = CommandSpawn {
        program: script.into_os_string(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    let _pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    // The sentinel is still the same open file: the test closed or replaced nothing it did not
    // make.
    assert_eq!(identity(sentinel), before, "the parent's own descriptor is untouched");
    assert!(before.is_some());
    // SAFETY: `stray` and `sentinel` are the copies made above, each closed once here.
    unsafe {
        libc::close(stray);
        libc::close(sentinel);
    }
    assert_eq!(std::fs::read_to_string(&out).expect("written").trim(), "closed");
}

/// A bare name is found on the PATH of the same environment snapshot the program gets: a PATH
/// changed after the snapshot, as another thread could, picks neither the program nor its PATH.
/// It runs in its own process, since it changes the process-wide PATH.
#[cfg(unix)]
#[test]
fn a_bare_name_is_found_on_the_path_the_program_gets() {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::path_snapshot_fixture",
            "--ignored",
            "--nocapture",
        ])
        .env("SONICTERM_PATH_SNAPSHOT_FIXTURE", "1")
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && text.contains("1 passed"), "{text}{errors}");
}

/// Child fixture: the program is found on, and gets, the one environment snapshot, even when the
/// environment changes right after it was read.
#[cfg(unix)]
#[test]
#[ignore = "child fixture for a_bare_name_is_found_on_the_path_the_program_gets"]
fn path_snapshot_fixture() {
    use std::os::unix::fs::PermissionsExt;
    assert!(std::env::var_os("SONICTERM_PATH_SNAPSHOT_FIXTURE").is_some(), "started by the parent");
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    for folder in ["first", "second"] {
        let dir = root.path().join(folder);
        std::fs::create_dir(&dir).expect("folder");
        let probe = dir.join("sonicterm-path-probe");
        let body = format!(
            "#!/bin/sh\nprintf '%s %s %s %s' {folder} \"$PATH\" \"$SONICTERM_LATE_VAR\" \"$SONICTERM_GONE_VAR\" > '{}'\n",
            out.display()
        );
        std::fs::write(&probe, body).expect("write");
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let first = root.path().join("first");
    let second = root.path().join("second");
    let saved = std::env::var_os("PATH");
    std::env::set_var("PATH", &first);
    std::env::set_var("SONICTERM_GONE_VAR", "kept");
    let changed = second.clone();
    crate::pty::pty_spawn::AFTER_SNAPSHOT.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || {
            std::env::set_var("PATH", &changed);
            std::env::set_var("SONICTERM_LATE_VAR", "late");
            std::env::remove_var("SONICTERM_GONE_VAR");
        }));
    });
    let spawn = CommandSpawn {
        program: "sonicterm-path-probe".into(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    let result = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    crate::pty::pty_spawn::AFTER_SNAPSHOT.with_borrow_mut(|hook| *hook = None);
    std::env::remove_var("SONICTERM_LATE_VAR");
    std::env::remove_var("SONICTERM_GONE_VAR");
    match saved {
        Some(path) => std::env::set_var("PATH", path),
        None => std::env::remove_var("PATH"),
    }
    let _pty = result.expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let ran = std::fs::read_to_string(&out).expect("written");
    // Only the snapshot reaches the program, never a later read of the environment: a variable
    // set after the snapshot is absent and one removed after it is still there.
    assert_eq!(ran, format!("first {}  kept", first.display()), "found and run on one snapshot");
}

/// With `close_range`, the process's own descriptor list and the descriptor listing all failing
/// in the child, a direct launch is refused with its reason, and nothing runs.
#[cfg(unix)]
#[test]
fn a_direct_launch_that_cannot_close_its_descriptors_is_refused() {
    use crate::pty::pty_direct_exec::{Failures, FAILURES};
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("ran");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), format!("echo ran > '{}'", out.display()).into()],
        cwd: root.path().to_path_buf(),
    };
    FAILURES.set(Failures { range: true, list: true, listing: true });
    let result = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    FAILURES.set(Failures::default());
    let error = result.err().expect("refused");
    // The exact text the user reads, not the constant it is built from, so a changed message fails.
    assert_eq!(
        error.to_string(),
        "cannot run sh: cannot close inherited descriptors safely on this system"
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(!out.exists(), "nothing ran");
    let ran = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    assert!(ran.is_ok(), "the same launch runs when a way works: {:?}", ran.err());
}

/// A direct launch reads the app's environment once, and only that read reaches the program:
/// given a reader whose environment differs from the process's own (another `PATH`, a variable
/// only it has, no `HOME`), the program is found on the reader's `PATH` and sees exactly the
/// reader's variables, so any other read of the process's environment would show. Run in a
/// child process, which sets its own `HOME`, so the test holds with `HOME` unset in the parent.
#[cfg(unix)]
#[test]
#[ignore = "child fixture for a_direct_launch_reads_the_environment_once"]
fn environment_read_once_fixture() {
    use std::os::unix::fs::PermissionsExt;
    assert!(std::env::var_os("SONICTERM_ENV_READ_ONCE").is_some(), "started by the parent");
    let root = tempfile::tempdir().expect("tempdir");
    // This fixture is alone in its process (one test thread), so setting HOME races nothing.
    std::env::set_var("HOME", root.path());
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    let out = root.path().join("out");
    let probe = bin.join("sonicterm-reader-probe");
    let body = format!(
        "#!/bin/sh\nprintf '%s|%s|%s' \"$PATH\" \"$SONICTERM_READER_ONLY\" \"${{HOME-unset}}\" > '{}'\n",
        out.display()
    );
    std::fs::write(&probe, body).expect("write");
    std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert!(std::env::var_os("HOME").is_some(), "the process has a HOME the reader leaves out");
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = std::rc::Rc::clone(&reads);
    let path = bin.clone();
    crate::pty::pty_spawn::READ_ENV.with_borrow_mut(|read| {
        *read = Some(Box::new(move || {
            counted.set(counted.get() + 1);
            vec![("PATH".into(), path.clone().into()), ("SONICTERM_READER_ONLY".into(), "1".into())]
        }));
    });
    let spawn = CommandSpawn {
        program: "sonicterm-reader-probe".into(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    let result = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    crate::pty::pty_spawn::READ_ENV.with_borrow_mut(|read| *read = None);
    let pty = result.expect("found on the reader's PATH");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        while pty.out_rx.try_recv().is_ok() {}
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let got = std::fs::read_to_string(&out).expect("written");
    assert_eq!(got, format!("{}|1|unset", bin.display()), "only the reader's environment");
    assert_eq!(reads.get(), 1, "one read");
}

/// The one-read fixture, run in a child process that sets its own `HOME`.
#[cfg(unix)]
#[test]
fn a_direct_launch_reads_the_environment_once() {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::environment_read_once_fixture",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("SONICTERM_ENV_READ_ONCE", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && text.contains("1 passed"), "{text}{errors}");
}

/// A direct launch with no stand-in reader enumerates the process's raw environment exactly
/// once: `CountedEnv` counts each enumeration read, not each `read_raw_env` call, so a second
/// enumeration anywhere on that path fails here.
#[cfg(unix)]
#[test]
fn a_direct_launch_makes_one_raw_environment_read() {
    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "exit 0".into()],
        cwd: root.path().to_path_buf(),
    };
    let before = crate::pty::pty_spawn::RAW_ENV_READS.get();
    let pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    let reads = crate::pty::pty_spawn::RAW_ENV_READS.get() - before;
    assert!(pty.is_ok(), "the launch runs: {:?}", pty.err());
    assert_eq!(reads, 1, "exactly one raw enumeration of the environment per launch");
}

/// What a direct launch's program gets on top of the app's environment: the terminal identity,
/// the launch's extra variables (an inherited shell token removed), and a `SHELL` when the app
/// has none. Run in a child process so the app's own `SHELL` can be unset there.
#[cfg(unix)]
#[test]
fn a_direct_launch_adds_its_own_variables_to_the_snapshot() {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::direct_launch_variables_fixture",
            "--ignored",
            "--nocapture",
        ])
        .env("SONICTERM_DIRECT_VARIABLES_FIXTURE", "1")
        .env_remove("SHELL")
        .env("TERM", "dumb")
        .env("TERM_PROGRAM", "Elsewhere")
        .env(crate::pty::SHELL_TOKEN_ENV, "inherited")
        .output()
        .expect("run the fixture");
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && text.contains("1 passed"), "{text}{errors}");
}

#[cfg(unix)]
#[test]
#[ignore = "child fixture for a_direct_launch_adds_its_own_variables_to_the_snapshot"]
fn direct_launch_variables_fixture() {
    assert!(
        std::env::var_os("SONICTERM_DIRECT_VARIABLES_FIXTURE").is_some(),
        "started by the parent"
    );
    assert!(std::env::var_os("SHELL").is_none(), "the parent unset SHELL");
    assert_eq!(std::env::var("TERM").as_deref(), Ok("dumb"), "the parent's own TERM");
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    // The test binary itself writes what it got, so no shell sits between: a shell would set
    // `SHELL` on its own.
    let spawn = CommandSpawn {
        program: std::env::current_exe().expect("test binary").into_os_string(),
        args: [
            "--exact",
            "pty::pty_spawn::pty_spawn_tests::environment_dump_fixture",
            "--ignored",
            "--test-threads=1",
        ]
        .map(std::ffi::OsString::from)
        .into(),
        cwd: root.path().to_path_buf(),
    };
    std::env::set_var("SONICTERM_ENV_DUMP", &out);
    let opts = ShellSpawnOpts {
        extra_env: vec![("SONICTERM_PANE_ID".to_owned(), "42".to_owned())],
        ..ShellSpawnOpts::default()
    };
    let pty = SelfSpawnedPty::spawn_command(&spawn, 80, 24, &opts).expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !out.exists() && std::time::Instant::now() < deadline {
        while pty.out_rx.try_recv().is_ok() {}
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pty.finish(std::time::Duration::from_secs(20));
    assert!(out.with_extension("exited").exists(), "the dump finished its exit work first");
    let got = std::fs::read_to_string(&out).expect("written");
    let value = |name: &str| {
        got.lines().find_map(|line| line.strip_prefix(&format!("{name}="))).map(str::to_owned)
    };
    assert_eq!(value("TERM").as_deref(), Some("xterm-256color"), "{got}");
    assert_eq!(value("TERM_PROGRAM").as_deref(), Some("SonicTerm"), "{got}");
    assert_eq!(value("SONICTERM_PANE_ID").as_deref(), Some("42"), "{got}");
    assert_eq!(value("token_present").as_deref(), Some("false"), "the token is gone: {got}");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(&out).expect("the dump").permissions(),
    );
    assert_eq!(mode & 0o777, 0o600, "only its owner can read the dump");
    assert_eq!(got.lines().count(), 5, "only the asserted keys: {got}");
    assert!(value("SHELL").is_some_and(|shell| shell.starts_with('/')), "a SHELL is set: {got}");
}

/// Probe run as a direct launch: write the variables the parent asserts on, and only those, one
/// `NAME=value` per line, to a new file only its owner can read, which `SONICTERM_ENV_DUMP`
/// names. The token is written as present or not, never its value.
#[cfg(unix)]
#[test]
#[ignore = "child fixture for a_direct_launch_adds_its_own_variables_to_the_snapshot"]
fn environment_dump_fixture() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(out_path) = std::env::var_os("SONICTERM_ENV_DUMP") else {
        // When: `SONICTERM_ENV_DUMP` is unset, this was not started by the parent.
        panic!("started by the parent");
    };
    let mut lines: Vec<String> = ["TERM", "TERM_PROGRAM", "SONICTERM_PANE_ID", "SHELL"]
        .into_iter()
        .filter_map(|name| {
            std::env::var_os(name).map(|value| format!("{name}={}", value.to_string_lossy()))
        })
        .collect();
    let token = std::env::var_os(crate::pty::SHELL_TOKEN_ENV).is_some();
    lines.push(format!("token_present={token}"));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&out_path)
        .expect("create the dump");
    file.write_all(lines.join("\n").as_bytes()).expect("write the variables");
    drop(file);
    write_exit_marker(std::path::Path::new(&out_path));
}

/// The last thing a test-binary child does under a PTY, after a pause that leaves its parent
/// time to drop the PTY too early: write `<out>.exited` next to its output.
#[cfg(unix)]
fn write_exit_marker(out: &std::path::Path) {
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::write(out.with_extension("exited"), b"exited").expect("write the exit marker");
}

/// The item that starts at `head` in `code`, through its matching closing brace.
fn item<'a>(code: &'a str, head: &str) -> &'a str {
    let start = code.find(head).unwrap_or_else(|| panic!("{head} is in the launch path"));
    let open = start + code[start..].find('{').expect("a body");
    let mut depth = 0;
    for (offset, byte) in code[open..].bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &code[start..=open + offset];
        }
    }
    &code[start..]
}

/// Every raw environment read in `body`, once per occurrence, in source order, whitespace ignored.
fn raw_env_reads(body: &str) -> Vec<&'static str> {
    let flat: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let mut found: Vec<(usize, &'static str)> =
        ["vars_os(", "env::vars(", "env::var(", "env::var_os("]
            .into_iter()
            .flat_map(|read| flat.match_indices(read).map(move |(at, _)| (at, read)))
            .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, read)| read).collect()
}

/// The Unix launch path reads the raw environment only in `read_raw_env`: `spawn_command`,
/// `spawn_built`, `EnvSnapshot` and its impls, and `spawn_direct` hold no `vars_os(`,
/// `env::var(` or `env::var_os(` in their code, comments and strings skipped.
#[test]
fn the_launch_path_reads_the_raw_environment_only_through_read_raw_env() {
    let spawn = code_only(include_str!("pty_spawn.rs"));
    let direct = code_only(include_str!("pty_direct_exec.rs"));
    assert_eq!(
        raw_env_reads(item(&spawn, "fn read_raw_env(")),
        ["vars_os("],
        "exactly one raw enumeration call site, counted by occurrence"
    );
    assert_eq!(spawn.matches("vars_os(").count(), 1, "no other enumeration in the launch file");
    let flat: String = item(&spawn, "fn read_raw_env(").split_whitespace().collect();
    assert!(flat.contains("CountedEnv::new(std::env::vars_os())"), "the enumeration is counted");
    let bodies = [
        ("spawn_command", item(&spawn, "pub fn spawn_command(")),
        ("spawn_built", item(&spawn, "fn spawn_built(")),
        ("EnvSnapshot", item(&spawn, "pub(super) struct EnvSnapshot")),
        ("impl EnvSnapshot", item(&spawn, "impl EnvSnapshot {")),
        ("impl ChildEnv for EnvSnapshot", item(&spawn, "impl ChildEnv for EnvSnapshot {")),
        ("spawn_direct", item(&direct, "pub(super) fn spawn_direct(")),
    ];
    for (name, body) in bodies {
        assert_eq!(raw_env_reads(body), Vec::<&str>::new(), "{name} reads the environment itself");
    }
}

/// Where `files`, each (path, code with comments and literals blanked), name the environment's
/// enumeration other than at the one wrapped call site in `read_raw_env`, as `path:line`.
fn stray_env_enumerations(files: &[(String, String)]) -> Vec<String> {
    let ident = |chr: Option<char>| chr.is_some_and(|chr| chr.is_alphanumeric() || chr == '_');
    let words = |code: &str, word: &str| -> Vec<usize> {
        let whole = |at: usize| {
            !ident(code[..at].chars().next_back()) && !ident(code[at + word.len()..].chars().next())
        };
        code.match_indices(word).map(|(at, _)| at).filter(|&at| whole(at)).collect()
    };
    let flat = |text: &str| text.chars().filter(|chr| !chr.is_whitespace()).collect::<String>();
    let mut found = Vec::new();
    let mut wrapped = false;
    for (name, code) in files {
        let body = (name == "pty_spawn.rs")
            .then(|| code.find("fn read_raw_env("))
            .flatten()
            .map(|start| (start, start + item(&code[start..], "fn read_raw_env(").len()));
        let mut at: Vec<usize> = words(code, "vars_os");
        at.extend(words(code, "vars"));
        at.sort_unstable();
        let mut lines = Vec::new();
        for at in at {
            let allowed = !wrapped
                && body.is_some_and(|(start, end)| start <= at && at < end)
                && flat(&code[..at]).ends_with("CountedEnv::new(std::env::")
                && flat(&code[at..]).starts_with("vars_os())");
            if allowed {
                // When: this is the first wrapped call in `read_raw_env`, the one read it makes.
                wrapped = true;
                continue;
            }
            let line = code[..at].matches('\n').count() + 1;
            if !lines.contains(&line) {
                // When: no earlier occurrence on this line was reported.
                lines.push(line);
                found.push(format!("{name}:{line}"));
            }
        }
    }
    if !wrapped {
        // When: no file holds the wrapped call in `read_raw_env`, the one read is gone.
        found.push("pty_spawn.rs: no wrapped call in read_raw_env".to_owned());
    }
    found
}

/// Every `.rs` file of this crate's `src`, as (file name, code with comments and literals blanked).
fn crate_code() -> Vec<(String, String)> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src.clone()];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read a source folder") {
            let path = entry.expect("a folder entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).expect("read a source file");
                let name = path.strip_prefix(&src).expect("under src").to_string_lossy();
                found.push((name.replace('\\', "/"), code_only(&text)));
            }
        }
    }
    found.sort();
    found
}

/// The crate enumerates the environment at one place only: the wrapped call in `read_raw_env`.
/// Any other `vars_os` or `vars`, by a path, an import, an alias or a glob, fails.
#[test]
fn the_crate_enumerates_the_environment_only_in_read_raw_env() {
    let files = crate_code();
    assert!(files.iter().any(|(name, _)| name == "pty_spawn.rs"), "the scan reads the crate");
    assert_eq!(stray_env_enumerations(&files), Vec::<String>::new());
}

/// The enumeration scan's own reading: an alias, an import, a glob and a second wrapped call all
/// fail; the one wrapped call, comments and literals do not.
#[test]
fn the_enumeration_scan_refuses_every_other_spelling() {
    let one = "fn read_raw_env() -> Vec<(OsString, OsString)> {\n    CountedEnv::new(std::env::vars_os()).collect()\n}\n";
    let scan = |extra: &str| {
        let files = [
            ("pty_spawn.rs".to_owned(), code_only(&format!("{one}{extra}"))),
            (
                "other.rs".to_owned(),
                code_only("// vars_os()\nfn a() { let s = \"env::vars()\"; }\n"),
            ),
        ];
        stray_env_enumerations(&files)
    };
    assert_eq!(scan(""), Vec::<String>::new(), "the one wrapped call");
    let alias =
        "use std::env::vars_os as snapshot;\nfn count() -> usize {\n    snapshot().count()\n}\n";
    assert_eq!(scan(alias), ["pty_spawn.rs:4"], "an alias");
    let plain = "fn names() -> usize {\n    std::env::vars().count()\n}\n";
    assert_eq!(scan(plain), ["pty_spawn.rs:5"], "env::vars(");
    let grouped = "use std::env::{self, vars};\n";
    assert_eq!(scan(grouped), ["pty_spawn.rs:4"], "an import in a group");
    let second = "fn read_raw_env() -> Vec<(OsString, OsString)> {\n    let _ = CountedEnv::new(std::env::vars_os()).count();\n    CountedEnv::new(std::env::vars_os()).collect()\n}\n";
    let files = [("pty_spawn.rs".to_owned(), code_only(second))];
    assert_eq!(stray_env_enumerations(&files), ["pty_spawn.rs:3"], "a second wrapped call");
    let elsewhere = [
        ("pty_spawn.rs".to_owned(), code_only(one)),
        (
            "other.rs".to_owned(),
            code_only("fn b() {\n    CountedEnv::new(std::env::vars_os());\n}\n"),
        ),
    ];
    assert_eq!(stray_env_enumerations(&elsewhere), ["other.rs:2"], "a wrapped call elsewhere");
    let missing = [("pty_spawn.rs".to_owned(), code_only("fn read_raw_env() {}\n"))];
    assert_eq!(stray_env_enumerations(&missing), ["pty_spawn.rs: no wrapped call in read_raw_env"]);
}

/// The scan's own reading: comments, strings and raw strings are data, a lifetime is code.
#[test]
fn the_launch_path_scan_skips_comments_and_strings() {
    let code = code_only("fn a<'a>(x: &'a str) { /* vars_os( */ let s = \"env::var(\"; let r = r#\"vars_os(\"#; let c = '\"'; vars_os() }\n// env::var_os(\n");
    assert_eq!(raw_env_reads(&code), ["vars_os("]);
    assert!(code.contains("fn a<'a>(x: &'a str)"), "{code}");
    let twice =
        "fn read_raw_env() { let _ = std::env::vars_os().count(); std::env::vars_os().collect() }";
    assert_eq!(raw_env_reads(twice), ["vars_os(", "vars_os("], "each occurrence counts");
}
