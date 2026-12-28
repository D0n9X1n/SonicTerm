use super::*;

/// The foreground group is read past a process name that itself holds blanks and parentheses, and
/// a shell at its prompt or without a terminal has none of its own.
#[test]
fn a_stat_line_names_the_foreground_group() {
    for (line, expected) in [
        ("100 (zsh) S 99 100 100 34816 100 4194304", Some(None)),
        ("100 (zsh) S 99 100 100 34816 250 4194304", Some(Some(250))),
        ("100 (a ) b) (c) S 99 100 100 34816 250 0", Some(Some(250))),
        ("100 (zsh) S 99 100 100 0 -1 0", Some(None)),
        ("100 (zsh) S 99 100 100 34816 0 0", Some(None)),
        ("100 (zsh) S 99 x 100 34816 250", None),
        ("100 (zsh) S 99 100", None),
        ("", None),
    ] {
        assert_eq!(foreground_group(line), expected, "{line}");
    }
}

/// A Windows shell without a program under it, or with only its own helpers, still has the
/// terminal; anything else it started has it instead.
#[test]
fn windows_helpers_do_not_hold_the_terminal() {
    for (root, leaf, is_root, name) in [
        ((1, "pwsh"), (1, "pwsh"), true, "pwsh"),
        ((1, "pwsh"), (2, "conhost"), true, "pwsh"),
        ((1, "wsl"), (2, "wslhost"), true, "wsl"),
        ((1, "bash"), (2, "bash"), true, "bash"),
        ((1, "pwsh"), (2, "vim"), false, "vim"),
        ((1, "cmd"), (2, "cmd"), false, "cmd"),
        ((1, "pwsh"), (2, ""), false, ""),
    ] {
        let expected = TerminalHolder { name: name.to_owned(), is_root };
        assert_eq!(windows_holder(root, leaf), expected, "{root:?} {leaf:?}");
    }
}

/// A process that does not exist has no holder.
#[test]
fn a_missing_process_has_no_holder() {
    assert_eq!(terminal_holders(&[u32::MAX - 1]), [None]);
    assert!(terminal_holders(&[]).is_empty());
}

/// A real shell on a real terminal: it holds the terminal at its prompt, a program it runs takes
/// it, one that ignores hangups and interrupts too, and a background job does not.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_real_shell_gives_its_terminal_to_what_it_runs() {
    use std::time::{Duration, Instant};
    let pty = crate::pty::PtyHandle::spawn_with_args(
        "/bin/bash",
        &["--norc".into(), "-i".into()],
        80,
        24,
    )
    .or_else(|_| crate::pty::PtyHandle::spawn_with_args("/bin/sh", &["-i".into()], 80, 24))
    .expect("a shell");
    let root = pty.pid().expect("a live shell");
    let wait_for = |what: &str, holds: &dyn Fn(&TerminalHolder) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let holder = terminal_holders(&[root]).pop().flatten();
            if holder.as_ref().is_some_and(holds) {
                // When: `holds` accepts the holder, the shell reached the wanted state.
                return;
            }
            assert!(Instant::now() < deadline, "{what}: {holder:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let type_line = |line: &str| pty.send_input_nonblocking(line.as_bytes().to_vec()).unwrap();
    wait_for("the prompt", &|holder| holder.is_root);
    // The marker file proves the background job started before the shell is asked about.
    let marker = std::env::temp_dir().join(format!("sonicterm-holder-{}", std::process::id()));
    type_line(&format!("sleep 600 & touch '{}'\n", marker.display()));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "the background job never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_file(&marker);
    wait_for("the prompt beside a background job", &|holder| holder.is_root);
    type_line("(trap '' HUP INT TERM; exec sleep 600)\n");
    wait_for("a running program", &|holder| !holder.is_root && holder.name == "sleep");
    let started = Instant::now();
    assert!(terminal_holders(&[root])[0].is_some());
    assert!(started.elapsed() < Duration::from_secs(10), "the check waits for nobody");
    drop(pty);
}
