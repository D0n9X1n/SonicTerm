use super::*;
#[cfg(windows)]
use crate::pty::pty_test_support::lock_live_pty_test;

fn env_str<'a>(builder: &'a CommandBuilder, name: &str) -> &'a str {
    builder.get_env(name).and_then(|v| v.to_str()).unwrap()
}

#[test]
fn child_pty_env_uses_configured_term_program() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_pty_env(&mut builder, "WezTerm");

    assert_eq!(env_str(&builder, "TERM"), "xterm-256color");
    assert_eq!(env_str(&builder, "COLORTERM"), "truecolor");
    assert_eq!(env_str(&builder, "TERM_PROGRAM"), "WezTerm");
    // Not SonicTerm's own version. See
    // `an_advertised_name_carries_a_version_that_names_gates_accept`.
    assert_eq!(env_str(&builder, "TERM_PROGRAM_VERSION"), "20230712-072601");
}

#[test]
fn running_as_ourselves_advertises_our_own_version() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_pty_env(&mut builder, ShellSpawnOpts::DEFAULT_TERM_PROGRAM);

    assert_eq!(env_str(&builder, "TERM_PROGRAM"), "SonicTerm");
    assert_eq!(env_str(&builder, "TERM_PROGRAM_VERSION"), env!("CARGO_PKG_VERSION"));
}

#[test]
fn an_advertised_name_carries_a_version_that_names_gates_accept() {
    // A name/version pair has to be internally consistent to be useful:
    // programs gate features on the version *of the terminal the name
    // claims*. WezTerm versions by datestamp and consumers compare those
    // lexically, so a semver string sorts below every datestamp — the tool
    // takes its WezTerm branch on the name, then disables the features it
    // just decided the terminal was too old for.
    //
    // Asserting the pair rather than either field: checking only that the
    // version is non-empty, or only that the name is passed through, would
    // both pass against the mismatch this exists to prevent.
    let mut builder = CommandBuilder::new("sh");
    apply_child_pty_env(&mut builder, "WezTerm");
    let advertised = env_str(&builder, "TERM_PROGRAM_VERSION");

    // The threshold editors test for styled-underline support.
    const CONSUMER_GATE: &str = "20210203-095643";
    assert!(
        advertised > CONSUMER_GATE,
        "advertised WezTerm version {advertised:?} sorts below the gate \
         {CONSUMER_GATE:?}, so capability checks against the claimed identity fail"
    );

    // And SonicTerm's own version would NOT have cleared it, which is the
    // defect this replaced.
    assert!(
        env!("CARGO_PKG_VERSION") < CONSUMER_GATE,
        "this test is vacuous if our own version already cleared the gate"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windowsapps_filter_skips_user_alias_but_allows_store_package() {
    assert!(is_windowsapps_alias_stub_path(
        "c:\\users\\dotan\\appdata\\local\\microsoft\\windowsapps\\pwsh.exe"
    ));
    assert!(!is_windowsapps_alias_stub_path(
        "c:\\program files\\windowsapps\\microsoft.powershell_7.6.2.0_x64__8wekyb3d8bbwe\\pwsh.exe"
    ));
}

/// Interactive PowerShell installs process-local file display links without changing clean test startup.
#[cfg(target_os = "windows")]
#[test]
fn powershell_links_are_embedded_only_in_interactive_startup() {
    let normal = shell_startup_args("pwsh.exe", ShellSpawnOpts::default());
    let command = normal.last().unwrap();
    assert!(command.contains("Format-SonicTermFileItem"));
    assert!(command.contains("$uri.AbsoluteUri"));
    assert!(!command.contains("Set-Alias"));
    let clean = shell_startup_args(
        "pwsh.exe",
        ShellSpawnOpts { clean_e2e: true, ..ShellSpawnOpts::default() },
    );
    assert!(!clean.iter().any(|arg| arg.contains("Format-SonicTermFileItem")));
}

/// The normal PTY path runs linked-directory regression without profile edits and reaps its shell on a deadline.
#[cfg(target_os = "windows")]
#[test]
fn powershell_link_view_executes_through_pty() {
    let _live_pty_guard = lock_live_pty_test();
    let shell = resolve_windows_default_shell_with(
        || path_lookup("pwsh.exe"),
        registered_pwsh,
        windowsapps_store_pwsh,
        || None,
    );
    assert_eq!(
        shell_file_name(&shell),
        "pwsh.exe",
        "PowerShell 7 is required for linked directory verification"
    );
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/test-powershell-integration.ps1");
    let command = format!("& '{}'", script.to_string_lossy().replace('\'', "''"));
    let pty = PtyHandle::spawn_with_args(
        &shell,
        &["-NoLogo".into(), "-NoProfile".into(), "-Command".into(), command],
        120,
        30,
    )
    .unwrap();
    pty.send_input_nonblocking(b"\x1b[1;1R".to_vec()).unwrap();
    let probe = pty.child_exit_probe();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut output = Vec::new();
    while Instant::now() < deadline {
        while let Ok(chunk) = pty.out_rx.try_recv() {
            output.extend_from_slice(&chunk);
        }
        if probe.has_exited().unwrap() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(probe.has_exited().unwrap(), "PowerShell link checks timed out");
    while let Ok(chunk) = pty.out_rx.try_recv() {
        output.extend_from_slice(&chunk);
    }
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("PowerShell file links: PASS"), "{output}");
}

#[cfg(target_os = "windows")]
#[test]
fn powershell_interactive_args_force_utf8_codepage() {
    let args = interactive_shell_args("pwsh.exe");
    assert!(args.iter().any(|a| a == "-NoLogo"));
    assert!(args.iter().any(|a| a == "-NoExit"));
    let command = args.last().expect("command arg present");
    assert!(command.contains("InputEncoding"));
    assert!(command.contains("OutputEncoding"));
    assert!(command.contains("chcp 65001"));
}

#[test]
fn resolve_spawn_shell_prefers_nonempty_override() {
    // An explicit, non-empty override wins verbatim (trimmed).
    assert_eq!(resolve_spawn_shell(Some("powershell.exe")), "powershell.exe");
    assert_eq!(resolve_spawn_shell(Some("  pwsh.exe  ")), "pwsh.exe");
    // None / empty / whitespace fall back to auto-detect (= default_shell()).
    assert_eq!(resolve_spawn_shell(None), default_shell());
    assert_eq!(resolve_spawn_shell(Some("")), default_shell());
    assert_eq!(resolve_spawn_shell(Some("   ")), default_shell());
}

/// Unix shell selection accepts only executable candidates and preserves priority.
#[cfg(unix)]
#[test]
fn unix_default_shell_prefers_valid_environment_then_passwd_then_sh() {
    let executable =
        |path: &Path| matches!(path.to_str(), Some("/env/sh" | "/passwd/sh" | "/bin/sh"));

    assert_eq!(
        resolve_unix_default_shell_with(Some("/env/sh"), Some("/passwd/sh"), executable),
        "/env/sh"
    );
    assert_eq!(
        resolve_unix_default_shell_with(Some("/missing"), Some("/passwd/sh"), executable),
        "/passwd/sh"
    );
    assert_eq!(
        resolve_unix_default_shell_with(Some("  "), Some("/missing"), executable),
        "/bin/sh"
    );
}

/// Unix shell selection rejects a non-executable file rather than trusting its pathname.
#[cfg(unix)]
#[test]
fn unix_default_shell_rejects_non_executable_candidates() {
    let executable = |path: &Path| path == Path::new("/bin/sh");

    assert_eq!(
        resolve_unix_default_shell_with(
            Some("/tmp/plain-file"),
            Some("/tmp/passwd-file"),
            executable
        ),
        "/bin/sh"
    );
}

/// The `SHELL` fallback asks the system whether this user may execute the file: a file the
/// caller owns with mode 0001 (execute for others only) is refused and gives /bin/sh, and a 0700
/// file is accepted. Root may execute any file with an execute bit, so it is skipped there.
#[cfg(unix)]
#[test]
fn unix_shell_executable_check_asks_access_for_this_user() {
    use std::os::unix::fs::PermissionsExt;
    let effective =
        // SAFETY: `geteuid` only reads this process's effective user id.
        unsafe { libc::geteuid() };
    if effective == 0 {
        // When: `effective == 0`, root passes X_OK for any execute bit, so there is nothing to tell apart.
        eprintln!("skipped: running as root");
        return;
    }
    let root = tempfile::tempdir().expect("tempdir");
    let others_only = root.path().join("others-only");
    let owner = root.path().join("owner");
    for (path, mode) in [(&others_only, 0o001), (&owner, 0o700)] {
        std::fs::write(path, "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }
    assert!(!unix_shell_is_executable(&others_only), "mode 0001 is not executable by its owner");
    let refused =
        resolve_unix_default_shell_with(others_only.to_str(), None, unix_shell_is_executable);
    assert_eq!(refused, "/bin/sh", "the refused SHELL falls back to /bin/sh");
    assert!(unix_shell_is_executable(&owner), "mode 0700 is executable by its owner");
    assert!(!unix_shell_is_executable(root.path()), "a directory is no shell");
}

#[cfg(target_os = "windows")]
#[test]
fn windows_default_shell_prefers_registered_pwsh_before_store_and_legacy() {
    let chosen = resolve_windows_default_shell_with(
        || None,
        || Some("registered-pwsh.exe".into()),
        || Some("store-pwsh.exe".into()),
        || Some("powershell.exe".into()),
    );
    assert_eq!(chosen, "registered-pwsh.exe");
}

#[cfg(target_os = "windows")]
#[test]
fn windows_default_shell_priority_and_fallback_are_stable() {
    assert_eq!(
        resolve_windows_default_shell_with(
            || Some("path-pwsh.exe".into()),
            || Some("registered-pwsh.exe".into()),
            || Some("store-pwsh.exe".into()),
            || Some("powershell.exe".into()),
        ),
        "path-pwsh.exe"
    );
    assert_eq!(resolve_windows_default_shell_with(|| None, || None, || None, || None), "cmd.exe");
}

#[cfg(target_os = "windows")]
#[test]
fn registered_pwsh_resolves_to_a_real_powershell_7_when_present() {
    let Some(path) = registered_pwsh() else { return };
    assert!(std::path::Path::new(&path).is_file());
    assert_eq!(shell_file_name(&path), "pwsh.exe");
}

#[cfg(target_os = "windows")]
#[test]
fn store_pkg_version_parses_dir_name() {
    use std::path::PathBuf;
    let p = PathBuf::from(
        r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.6.2.0_x64__8wekyb3d8bbwe\pwsh.exe",
    );
    assert_eq!(store_pkg_version(&p), [7, 6, 2, 0]);
    // Unparseable / missing version sorts to all-zero.
    let q = PathBuf::from(r"C:\nope\pwsh.exe");
    assert_eq!(store_pkg_version(&q), [0, 0, 0, 0]);
}

#[cfg(target_os = "windows")]
#[test]
fn pick_highest_pwsh_chooses_newest_version() {
    use std::path::PathBuf;
    let wa = r"C:\Program Files\WindowsApps";
    let candidates = vec![
        PathBuf::from(format!(r"{wa}\Microsoft.PowerShell_7.4.0.0_x64__8wekyb3d8bbwe\pwsh.exe")),
        PathBuf::from(format!(r"{wa}\Microsoft.PowerShell_7.6.2.0_x64__8wekyb3d8bbwe\pwsh.exe")),
        PathBuf::from(format!(r"{wa}\Microsoft.PowerShell_7.10.0.0_x64__8wekyb3d8bbwe\pwsh.exe")),
    ];
    let picked = pick_highest_pwsh(&candidates).expect("a candidate");
    // 7.10 must beat 7.6 (numeric, not lexical).
    assert!(picked.to_string_lossy().contains("7.10.0.0"));
    // Empty list -> None.
    assert_eq!(pick_highest_pwsh(&[]), None);
}

#[cfg(target_os = "macos")]
#[test]
fn production_macos_zsh_starts_as_login_shell() {
    assert_eq!(shell_startup_args("/bin/zsh", ShellSpawnOpts::default()), vec!["-l"]);
}

#[cfg(target_os = "macos")]
#[test]
fn production_macos_bash_and_fish_start_as_login_shells() {
    assert_eq!(shell_startup_args("/bin/bash", ShellSpawnOpts::default()), vec!["--login"]);
    assert_eq!(
        shell_startup_args("/opt/homebrew/bin/fish", ShellSpawnOpts::default()),
        vec!["--login"]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn clean_e2e_keeps_profile_suppression() {
    let opts = ShellSpawnOpts { clean_e2e: true, ..ShellSpawnOpts::default() };
    assert_eq!(shell_startup_args("/bin/zsh", opts), vec!["-f"]);
}

#[test]
fn clean_e2e_disables_cmd_autorun() {
    // Protect Windows smoke from registry AutoRun commands while preserving ordinary cmd startup.
    let opts = ShellSpawnOpts { clean_e2e: true, ..ShellSpawnOpts::default() };
    assert_eq!(shell_startup_args("cmd.exe", opts), vec!["/D"]);
    assert!(shell_startup_args("cmd.exe", ShellSpawnOpts::default()).is_empty());
}

#[test]
fn clean_e2e_removes_only_shell_hook_environment() {
    // Protect deterministic POSIX smoke startup without replacing HOME or unrelated environment.
    let mut builder = CommandBuilder::new("/bin/sh");
    builder.env("ENV", "/tmp/env-hook");
    builder.env("BASH_ENV", "/tmp/bash-hook");
    builder.env("HOME", "/home/preserved");
    apply_clean_e2e_environment(&mut builder, true);
    assert!(builder.get_env("ENV").is_none());
    assert!(builder.get_env("BASH_ENV").is_none());
    assert_eq!(builder.get_env("HOME").and_then(|value| value.to_str()), Some("/home/preserved"));

    let mut ordinary = CommandBuilder::new("/bin/sh");
    ordinary.env("ENV", "/tmp/env-hook");
    ordinary.env("BASH_ENV", "/tmp/bash-hook");
    apply_clean_e2e_environment(&mut ordinary, false);
    assert_eq!(ordinary.get_env("ENV").and_then(|value| value.to_str()), Some("/tmp/env-hook"));
    assert_eq!(
        ordinary.get_env("BASH_ENV").and_then(|value| value.to_str()),
        Some("/tmp/bash-hook")
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn production_non_macos_shell_startup_stays_unchanged() {
    assert!(shell_startup_args("/bin/zsh", ShellSpawnOpts::default()).is_empty());
}

#[test]
fn applies_utf8_locale_when_launch_environment_has_no_locale() {
    assert!(should_apply_utf8_locale_fallback(None, None, None));
    assert_eq!(default_lang_utf8_locale(), "en_US.UTF-8");
    assert_eq!(default_lc_ctype_utf8_locale(), "UTF-8");
}

#[test]
fn skips_fallback_when_effective_locale_is_already_utf8() {
    assert!(!should_apply_utf8_locale_fallback(None, Some("UTF-8"), None));
    assert!(!should_apply_utf8_locale_fallback(None, None, Some("zh_CN.UTF-8")));
    assert!(!should_apply_utf8_locale_fallback(None, None, Some("en_US.UTF8")));
}

#[test]
fn fills_lc_ctype_when_lang_is_present_but_not_utf8() {
    assert!(should_apply_utf8_locale_fallback(None, None, Some("C")));
}

#[test]
fn preserves_explicit_lc_all_override() {
    assert!(!should_apply_utf8_locale_fallback(Some("C"), None, None));
}

/// Extra variables (the pane identity an agent reads) are added after the terminal identity,
/// so they reach the child, and a later entry for the same name wins.
#[test]
fn extra_env_reaches_the_child_after_the_terminal_identity() {
    let mut builder = CommandBuilder::new("sh");
    apply_child_pty_env(&mut builder, ShellSpawnOpts::DEFAULT_TERM_PROGRAM);
    apply_extra_env(
        &mut builder,
        &[
            ("SONICTERM_PANE_ID".to_owned(), "1".to_owned()),
            ("SONICTERM_PANE_ID".to_owned(), "42".to_owned()),
            ("TERM_PROGRAM".to_owned(), "Agent".to_owned()),
        ],
    );
    assert_eq!(env_str(&builder, "SONICTERM_PANE_ID"), "42");
    assert_eq!(env_str(&builder, "TERM_PROGRAM"), "Agent", "an explicit entry is applied last");
    assert!(ShellSpawnOpts::default().extra_env.is_empty());
}

/// A shell token SonicTerm inherited (started from another pane) never reaches a child: a direct
/// command gets none, and a shell pane gets only its own.
#[test]
fn an_inherited_shell_token_never_reaches_the_child() {
    let mut builder = CommandBuilder::new("sh");
    builder.env(SHELL_TOKEN_ENV, "inherited");
    apply_extra_env(&mut builder, &[]);
    assert_eq!(builder.get_env(SHELL_TOKEN_ENV), None, "a direct command gets no token");

    let mut builder = CommandBuilder::new("sh");
    builder.env(SHELL_TOKEN_ENV, "inherited");
    apply_extra_env(&mut builder, &[(SHELL_TOKEN_ENV.to_owned(), "own".to_owned())]);
    assert_eq!(env_str(&builder, SHELL_TOKEN_ENV), "own");
}

/// SonicTerm's PowerShell integration under a real ConPTY: a child exiting 3 twice, a failing
/// cmdlet and a cancelled `{` line each end with their own D (3, 3, 1, then a D without C), every
/// marker carries the token, and the shell's environment no longer holds it.
#[cfg(target_os = "windows")]
#[test]
fn powershell_integration_marks_commands_under_conpty() {
    let _live_pty_guard = lock_live_pty_test();
    let shell = resolve_windows_default_shell_with(
        || path_lookup("pwsh.exe"),
        registered_pwsh,
        windowsapps_store_pwsh,
        || None,
    );
    assert_eq!(shell_file_name(&shell), "pwsh.exe", "PowerShell 7 is required");
    let script = std::env::temp_dir().join(format!("sonicterm-pwsh-{}.ps1", std::process::id()));
    std::fs::write(&script, include_str!("../../../scripts/shell-integration.ps1")).unwrap();
    let token = "0123456789abcdef0123456789abcdef";
    let opts = ShellSpawnOpts {
        extra_env: vec![("SONICTERM_SHELL_TOKEN".into(), token.into())],
        ..ShellSpawnOpts::default()
    };
    let load = format!(". '{}'", script.to_string_lossy().replace('\'', "''"));
    let args = ["-NoLogo", "-NoProfile", "-NoExit", "-Command", &load].map(String::from);
    let pty = PtyHandle::spawn_with_args_and_opts(&shell, &args, 120, 30, opts).unwrap();
    let mut output = Vec::new();
    // Answer each cursor position query PSReadLine sends, as a terminal would, while collecting.
    let pump = |wait: Duration, output: &mut Vec<u8>| {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            while let Ok(chunk) = pty.out_rx.try_recv() {
                let queries = chunk.windows(4).filter(|window| window == b"\x1b[6n").count();
                for _ in 0..queries {
                    pty.send_input_nonblocking(b"\x1b[1;1R".to_vec()).unwrap();
                }
                output.extend_from_slice(&chunk);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    pump(Duration::from_secs(8), &mut output);
    let child = format!("& '{}' -NoProfile -Command 'exit 3'\r", shell.replace('\'', "''"));
    // A cmdlet error, then a native failure repeating the previous code (3), on one line: which
    // ended it is unknown, so no code, though `$LASTEXITCODE` did not change.
    let mixed = format!("Get-Item C:\\no\\such\\path -ErrorAction SilentlyContinue; {child}");
    let lines: [&[u8]; 7] = [
        child.as_bytes(),
        child.as_bytes(),
        b"Get-Item C:\\no\\such\\path\r",
        mixed.as_bytes(),
        b"if ($true) {\r",
        b"\x03",
        b"Write-Output ('token' + '-[' + $env:SONICTERM_SHELL_TOKEN + ']')\r",
    ];
    for line in lines {
        pty.send_input_nonblocking(line.to_vec()).unwrap();
        pump(Duration::from_secs(4), &mut output);
    }
    let _ = std::fs::remove_file(&script);
    let text = String::from_utf8_lossy(&output).replace(token, "<T>");
    let markers: Vec<&str> = text
        .split("\x1b]133;")
        .skip(1)
        .filter_map(|rest| rest.split('\x07').next())
        .filter(|marker| marker.ends_with("sonicterm_token=<T>"))
        .collect();
    // Each D's code, `None` for a D that carries none.
    let ends: Vec<Option<i32>> = markers
        .iter()
        .filter_map(|marker| marker.strip_prefix('D'))
        .map(|rest| rest.strip_prefix(';').and_then(|rest| rest.split(';').next()?.parse().ok()))
        .collect();
    assert_eq!(
        ends,
        [Some(3), Some(3), Some(1), None, Some(0), Some(0)],
        "D statuses: {markers:?}"
    );
    let kinds: String = markers.iter().map(|marker| &marker[..1]).collect();
    assert!(kinds.contains("ABDAB"), "the cancelled line's D follows no C: {kinds}");
    assert!(text.contains("token-[]"), "the shell's environment kept the token: {text}");
}

/// A home that is not UTF-8 is kept byte for byte, and an empty one is no home.
#[cfg(unix)]
#[test]
fn a_passwd_home_keeps_bytes_that_are_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let home = home_from_bytes(b"/home/caf\xe9".to_vec()).expect("a non-empty home");
    assert_eq!(home.as_os_str().as_bytes(), b"/home/caf\xe9");
    assert_eq!(home_from_bytes(Vec::new()), None);
}

/// The passwd read keeps a home that is not UTF-8 byte for byte: a record whose `pw_dir` ends in
/// 0xff comes out of the field read, and so of the home lookup, unchanged.
#[cfg(unix)]
#[test]
fn the_passwd_read_keeps_a_home_that_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let mut dir = *b"/home/caf\xff\0";
    let mut record: libc::passwd =
        // SAFETY: zeroed `passwd` is a valid value with every pointer null.
        unsafe { std::mem::zeroed() };
    record.pw_dir = dir.as_mut_ptr().cast();
    let read =
        // SAFETY: `pw_dir` points to the NUL-terminated `dir`, alive for the call; the rest is null.
        unsafe { record_field(&record, &|record: &libc::passwd| record.pw_dir) };
    assert_eq!(read.as_deref(), Some(&b"/home/caf\xff"[..]));
    let home = read.and_then(home_from_bytes).expect("a home");
    assert_eq!(home.as_os_str().as_bytes(), b"/home/caf\xff");
    let none =
        // SAFETY: every field of `record` but `pw_dir` is null.
        unsafe { record_field(&record, &|record: &libc::passwd| record.pw_shell) };
    assert_eq!(none, None, "a null field is no value");
}

/// A lookup standing in for `getpwuid_r`: it copies `dir` and `shell` into the caller's buffer
/// and points the record at them, after first asking for more room once.
#[cfg(unix)]
fn fake_lookup(
    dir: &'static [u8],
    shell: &'static [u8],
) -> impl Fn(&mut PasswdRead<'_>) -> libc::c_int {
    let asked = std::cell::Cell::new(false);
    move |read: &mut PasswdRead<'_>| {
        if !asked.replace(true) {
            // When: this is the first call, the buffer is reported too small, as a large record does.
            return libc::ERANGE;
        }
        let needed = dir.len() + shell.len() + 2;
        let buffer = &mut read.buffer[..needed];
        buffer[..dir.len()].copy_from_slice(dir);
        buffer[dir.len()] = 0;
        buffer[dir.len() + 1..needed - 1].copy_from_slice(shell);
        buffer[needed - 1] = 0;
        let start = buffer.as_mut_ptr();
        read.record.pw_dir = start.cast();
        let shell_start =
            // SAFETY: `dir.len() + 1` is inside the `needed` bytes of `buffer`.
            unsafe { start.add(dir.len() + 1) };
        read.record.pw_shell = shell_start.cast();
        *read.result = std::ptr::from_mut(read.record);
        0
    }
}

/// Through the real lookup path, retry included, a home that is not UTF-8 comes back byte for
/// byte, and a failed lookup gives no home.
#[cfg(unix)]
#[test]
fn the_passwd_lookup_returns_a_home_that_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let home = passwd_home_from(fake_lookup(b"/home/caf\xff", b"/bin/zsh")).expect("a home");
    assert_eq!(home.as_os_str().as_bytes(), b"/home/caf\xff");
    assert_eq!(passwd_home_from(|_: &mut PasswdRead<'_>| libc::EIO), None, "a failed lookup");
    assert_eq!(passwd_home_from(|_: &mut PasswdRead<'_>| 0), None, "no record found");
}

/// The passwd shell a direct launch's `SHELL` falls back to is the record's path exactly, a
/// trailing space included, when it runs, and `/bin/sh` when it does not, as portable-pty gives.
#[cfg(unix)]
#[test]
fn the_shell_fallback_keeps_the_passwd_path_exactly() {
    let named = |path: &Path| path == Path::new("/opt/odd shell ");
    let exact = passwd_default_shell_from(Some("/opt/odd shell ".into()), named);
    assert_eq!(exact, "/opt/odd shell ");
    assert_eq!(passwd_default_shell_from(Some("/opt/odd shell".into()), named), "/bin/sh");
    assert_eq!(passwd_default_shell_from(None, named), "/bin/sh");
    let shell =
        passwd_field(fake_lookup(b"/home/me", b"/opt/odd shell "), |record| record.pw_shell);
    assert_eq!(shell.as_deref(), Some(&b"/opt/odd shell "[..]), "the lookup keeps the space");
}
