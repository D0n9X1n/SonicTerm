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
    let reason = |error: anyhow::Error| {
        sanitize_spawn_error(std::ffi::OsStr::new("/secret/dir/tool"), &error).to_string()
    };
    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    assert_eq!(
        reason(missing.into()),
        "cannot run tool: the program or its interpreter was not found"
    );
    assert_eq!(
        reason(anyhow::anyhow!("/secret/dir/tool exploded")),
        "cannot run tool: the operating system refused to start it",
        "an error without a kind gets the generic reason and never its text"
    );
    #[cfg(unix)]
    assert_eq!(
        reason(std::io::Error::from_raw_os_error(libc::ENOEXEC).into()),
        "cannot run tool: the system cannot run this file's format, and no shell is used"
    );
}

/// A direct launch's terminal is resized through the handle, and the program reads the new size.
#[cfg(unix)]
#[test]
fn a_direct_launch_resizes_through_the_handle() {
    let root = tempfile::tempdir().expect("tempdir");
    let out = root.path().join("size");
    let script = format!(
        "while [ ! -e '{gate}' ]; do sleep 0.02; done; stty size > '{out}.partial' && mv '{out}.partial' '{out}'",
        gate = root.path().join("gate").display(),
        out = out.display(),
    );
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: root.path().into(),
    };
    let pty = PtyHandle::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("spawn");
    (pty.resize)(100, 30, (0, 0)).expect("resize");
    std::fs::write(root.path().join("gate"), b"").expect("open the gate");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let size = loop {
        while pty.out_rx.try_recv().is_ok() {}
        if let Ok(text) = std::fs::read_to_string(&out) {
            // When: the record exists, the program finished its atomic rename.
            break text;
        }
        assert!(std::time::Instant::now() < deadline, "the program wrote no size in time");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(size.trim(), "30 100");
}

/// A program can read the terminal's pixel size from its first instant, whichever way it was
/// started, and a resize or a new cell size updates it.
#[cfg(unix)]
#[test]
fn the_terminal_reports_its_pixel_size() {
    let opts = || ShellSpawnOpts { clean_e2e: true, cell_px: (10, 20), ..Default::default() };
    let direct =
        CommandSpawn { program: "/bin/cat".into(), args: Vec::new(), cwd: std::env::temp_dir() };
    let shell = ShellSpawnOpts { shell: Some("/bin/sh".into()), ..opts() };
    for pty in [
        PtyHandle::spawn_command(&direct, 80, 24, &opts()).expect("spawn directly"),
        PtyHandle::spawn_default_shell(80, 24, shell).expect("spawn a shell"),
    ] {
        let size = || {
            let master = pty.teardown.as_ref().expect("live custody").master.lock();
            let native = master.as_ref().and_then(|master| master.value.as_ref()).expect("master");
            let size = native.get_size().expect("read the size");
            (size.cols, size.rows, size.pixel_width, size.pixel_height)
        };
        assert_eq!(size(), (80, 24, 800, 480));
        (pty.resize)(100, 30, (9, 18)).expect("resize");
        assert_eq!(size(), (100, 30, 900, 540));
        (pty.resize)(100, 30, (18, 36)).expect("the cells grew");
        assert_eq!(size(), (100, 30, 1800, 1080));
    }
}
