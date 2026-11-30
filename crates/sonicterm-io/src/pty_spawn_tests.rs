use super::*;

#[test]
fn explicit_child_cwd_overrides_home() {
    let explicit = std::env::temp_dir();
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, Some(&explicit), Some("/home/fallback"));
    assert_eq!(builder.get_cwd().map(Path::new), Some(explicit.as_path()));
}

#[test]
fn child_cwd_uses_home_only_without_an_override() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, None, Some("/home/fallback"));
    assert_eq!(builder.get_cwd().map(Path::new), Some(Path::new("/home/fallback")));
}

#[test]
fn child_cwd_remains_unset_without_override_or_home() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_cwd(&mut builder, None, None);
    assert_eq!(builder.get_cwd(), None);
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

    apply_child_cwd(&mut builder, Some(&missing), Some("/home/fallback"));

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
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    let script = root.path().join("script");
    let held = std::fs::File::open(root.path()).expect("open");
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&held);
    let late = 977;
    let body = format!(
        "#!/bin/sh\nif [ -e /dev/fd/{late} ]; then echo open; else echo closed; fi > '{}'\n",
        out.display()
    );
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let spawn = CommandSpawn {
        program: script.into_os_string(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    crate::pty::pty_direct_exec::BEFORE_FORK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || {
            // SAFETY: `dup2` of the live `raw` onto the free number `late`; closed below.
            unsafe {
                libc::dup2(raw, late);
            }
        }));
    });
    let result = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default());
    crate::pty::pty_direct_exec::BEFORE_FORK.with_borrow_mut(|hook| *hook = None);
    let _pty = result.expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !out.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    // SAFETY: `late` was made by the hook above and is closed once here.
    unsafe {
        libc::close(late);
    }
    assert_eq!(std::fs::read_to_string(&out).expect("written").trim(), "closed");
}

/// While a thread keeps opening descriptors without close-on-exec through a direct launch, the
/// program holds none of them: the child closes everything from 3 after the fork.
#[cfg(unix)]
#[test]
fn descriptors_another_thread_opens_during_a_launch_are_not_inherited() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("out");
    let script = root.path().join("script");
    // The script lists what it holds; a shell's own listing holds at most one more.
    let body = format!("#!/bin/sh\nls /dev/fd > '{}'\n", out.display());
    std::fs::write(&script, body).expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let spawn = CommandSpawn {
        program: script.into_os_string(),
        args: Vec::new(),
        cwd: root.path().to_path_buf(),
    };
    let held_by_program = || {
        let _ = std::fs::remove_file(&out);
        let pty =
            PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !out.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(pty);
        let listed = std::fs::read_to_string(&out).expect("written");
        listed.split_whitespace().filter(|fd| fd.parse::<u32>().is_ok_and(|fd| fd > 2)).count()
    };
    // What the program holds with nothing else opening descriptors.
    let quiet = held_by_program();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opener = {
        let stop = stop.clone();
        let folder = root.path().to_path_buf();
        std::thread::spawn(move || {
            // Each pass holds a fresh inheritable descriptor for a moment, then lets it go.
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let file = std::fs::File::open(&folder).expect("open");
                let raw = std::os::unix::io::AsRawFd::as_raw_fd(&file);
                let copy =
                    // SAFETY: `dup` of the live `raw`; the copy is closed just below.
                    unsafe { libc::dup(raw) };
                std::thread::yield_now();
                // SAFETY: `copy` was made above and is closed once here.
                unsafe {
                    libc::close(copy);
                }
            }
        })
    };
    let busiest = (0..30).map(|_| held_by_program()).max().unwrap_or(0);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    opener.join().expect("the opener stops");
    assert!(busiest <= quiet, "the program inherited a descriptor ({busiest} > {quiet})");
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
    let pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !out.exists() && std::time::Instant::now() < deadline {
        while pty.out_rx.try_recv().is_ok() {}
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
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
}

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
    let high = libc::c_int::try_from(limit.rlim_cur.min(100_000)).unwrap_or(1024) - 1;
    let stray =
        // SAFETY: `dup2` of the live descriptor `raw` onto the free number `high`; it is closed
        // below.
        unsafe { libc::dup2(raw, high) };
    assert_eq!(stray, high, "a descriptor without close-on-exec at {high}");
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
    // SAFETY: `stray` is the copy made above, closed once here.
    unsafe {
        libc::close(stray);
    }
    assert_eq!(std::fs::read_to_string(&out).expect("written").trim(), "closed");
}
