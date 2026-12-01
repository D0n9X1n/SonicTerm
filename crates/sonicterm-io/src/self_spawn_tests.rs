// The runtime tests below are Unix-only; the pin and its reader run everywhere.
#[cfg(unix)]
use super::*;
use crate::source_scan::{code_only, without_comments};

/// Functions allowed to hand a test binary to `PtyHandle` themselves, each with why the helper
/// does not fit: they end the child on purpose, and say so.
const ENDS_ITS_CHILD_ON_PURPOSE: &[(&str, &str, &str)] = &[
    (
        "crates/sonicterm-app/src/app/test_hooks_close_baseline_detached_fixture.rs",
        "run_detached_preservation",
        "the close baseline measures the app's own teardown of a live console child, so the \
         child must still be running when the app closes the pane; Windows only, outside coverage",
    ),
    (
        "crates/sonicterm-app/examples/perf_scenarios/delivery.rs",
        "read_replay",
        "the delivery replay stops the role program once its checks complete, as a pane close \
         would; Windows only, outside coverage",
    ),
];

/// Every `.rs` file of the workspace's crates, as (repository-relative path, text).
fn workspace_sources() -> Vec<(String, String)> {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut stack = vec![crates.clone()];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read a source folder") {
            let path = entry.expect("a folder entry").path();
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            if path.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    // When: a source folder, not build output or a hidden folder.
                    stack.push(path);
                }
            } else if name.ends_with(".rs") {
                let text = std::fs::read_to_string(&path).expect("read a source file");
                let relative = path.strip_prefix(&crates).expect("under crates");
                found.push((format!("crates/{}", relative.to_string_lossy()), text));
            }
        }
    }
    found.sort();
    found
}

/// The functions in `code` (comments and literals already blanked) as (name, start, end) byte
/// ranges, outermost first; a nested function is its own range inside its parent's.
fn functions(code: &str) -> Vec<(String, usize, usize)> {
    let bytes = code.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(offset) = code[at..].find("fn ") {
        let start = at + offset;
        at = start + 3;
        let ident_before = start > 0 && {
            let byte = bytes[start - 1];
            byte.is_ascii_alphanumeric() || byte == b'_'
        };
        if ident_before {
            // When: `fn ` ends a longer word, it is not the keyword.
            continue;
        }
        let name: String = code[start + 3..]
            .chars()
            .take_while(|chr| chr.is_alphanumeric() || *chr == '_')
            .collect();
        let Some(open) = code[start..].find(['{', ';']).map(|offset| start + offset) else {
            // When: no body or terminator follows, the rest of the file is not a function.
            break;
        };
        if bytes[open] == b';' {
            // When: a declaration without a body, such as a trait method.
            continue;
        }
        let mut depth = 0usize;
        let mut end = code.len();
        for (offset, byte) in bytes[open..].iter().enumerate() {
            match byte {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + offset + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        found.push((name, start, end));
    }
    found
}

/// The innermost function holding byte `at`.
fn enclosing(functions: &[(String, usize, usize)], at: usize) -> Option<&(String, usize, usize)> {
    functions
        .iter()
        .filter(|(_, start, end)| *start <= at && at < *end)
        .min_by_key(|(_, start, end)| end - start)
}

/// Where `code` names the test's own executable: `current_exe(` in code, or a `CARGO_BIN_EXE_`
/// name, which only a literal spells, so `kept` (comments blanked, literals kept) is read for it.
fn self_references(code: &str, kept: &str) -> Vec<usize> {
    let mut at: Vec<usize> = code.match_indices("current_exe(").map(|(at, _)| at).collect();
    at.extend(kept.match_indices("CARGO_BIN_EXE_").map(|(at, _)| at));
    at
}

/// What the pin finds in one file: each function that names the test's own executable and a
/// direct `PtyHandle` spawn, and is not allowed to.
fn unwaited_self_spawns(path: &str, text: &str) -> Vec<String> {
    if path.ends_with("crates/sonicterm-io/src/self_spawn.rs") {
        // When: the helper itself is the one place that spawns and waits.
        return Vec::new();
    }
    let code = code_only(text);
    let kept = without_comments(text);
    let functions = functions(&code);
    let mut found = Vec::new();
    for at in self_references(&code, &kept) {
        let Some((name, start, end)) = enclosing(&functions, at) else {
            // When: a reference outside any function, such as in a constant, spawns nothing.
            continue;
        };
        let body: String = code[*start..*end].chars().filter(|chr| !chr.is_whitespace()).collect();
        let spawns = body.contains("PtyHandle::spawn");
        let allowed = ENDS_ITS_CHILD_ON_PURPOSE
            .iter()
            .any(|(file, function, _)| path.ends_with(file) && name == function);
        let line = code[..at].matches('\n').count() + 1;
        if spawns && !allowed {
            found.push(format!("{path}:{line} in fn {name}"));
        }
    }
    found.dedup();
    found
}

/// No test hands its own executable, or a sibling test binary, straight to `PtyHandle`: each goes
/// through [`SelfSpawnedPty`], which waits for the child's own exit before the drop, so a child
/// built for coverage always finishes writing its profile. Only the functions in
/// `ENDS_ITS_CHILD_ON_PURPOSE` are exempt, each with its reason.
#[test]
fn every_self_spawn_goes_through_the_helper() {
    let sources = workspace_sources();
    assert!(sources.len() > 1000, "the scan reads the workspace: {} files", sources.len());
    let found: Vec<String> =
        sources.iter().flat_map(|(path, text)| unwaited_self_spawns(path, text)).collect();
    assert_eq!(found, Vec::<String>::new(), "use sonicterm_io::self_spawn::SelfSpawnedPty");
    for (file, function, reason) in ENDS_ITS_CHILD_ON_PURPOSE {
        let (_, text) = sources
            .iter()
            .find(|(path, _)| path.ends_with(file))
            .unwrap_or_else(|| panic!("the exempt file {file} exists"));
        let code = code_only(text);
        assert!(
            functions(&code).iter().any(|(name, ..)| name == function),
            "the exempt fn {function} is still in {file} ({reason})"
        );
    }
}

/// The pin's own reading: a self-spawn in code is found, by `current_exe` or a binary name;
/// prose, a spawn of another program, an allowed function and the helper are not.
#[test]
fn the_self_spawn_pin_reads_code_not_prose() {
    let direct = "fn t() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = PtyHandle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(unwaited_self_spawns("crates/x/src/a.rs", direct), ["crates/x/src/a.rs:2 in fn t"]);
    let named = "fn u() {\n    let pty = PtyHandle::spawn_with_args(env!(\"CARGO_BIN_EXE_helper\"), &[], 80, 24);\n}\n";
    assert_eq!(unwaited_self_spawns("crates/x/src/a.rs", named), ["crates/x/src/a.rs:2 in fn u"]);
    let spread = "fn v() {\n    let spawn = CommandSpawn { program: std::env::current_exe().unwrap().into(), args: vec![], cwd: dir() };\n    let pty = PtyHandle :: spawn_command(&spawn, 80, 24, &opts);\n}\n";
    assert_eq!(unwaited_self_spawns("crates/x/src/a.rs", spread), ["crates/x/src/a.rs:2 in fn v"]);
    let helped = "fn w() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = SelfSpawnedPty::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(unwaited_self_spawns("crates/x/src/a.rs", helped), Vec::<String>::new());
    let prose = "// current_exe() then PtyHandle::spawn_command\nfn x() {\n    let s = \"current_exe() PtyHandle::spawn\";\n    let pty = PtyHandle::spawn(\"/bin/sh\", 80, 24);\n}\n";
    assert_eq!(unwaited_self_spawns("crates/x/src/a.rs", prose), Vec::<String>::new());
    let piped = "fn y() {\n    let child = Command::new(std::env::current_exe().unwrap()).spawn();\n}\nfn z() {\n    let pty = PtyHandle::spawn(\"/bin/sh\", 80, 24);\n}\n";
    assert_eq!(unwaited_self_spawns("crates/x/src/a.rs", piped), Vec::<String>::new());
    let (file, function, _) = ENDS_ITS_CHILD_ON_PURPOSE[1];
    let allowed = format!("fn {function}() {{\n    let exe = std::env::current_exe();\n    let pty = PtyHandle::spawn_with_args(&exe, &[], 80, 24);\n}}\n");
    assert_eq!(unwaited_self_spawns(file, &allowed), Vec::<String>::new());
    assert_eq!(
        unwaited_self_spawns("crates/sonicterm-io/src/self_spawn.rs", direct),
        Vec::<String>::new()
    );
}

/// A child that exits by itself is waited for: `finish` returns its exit status, and a plain drop
/// waits too.
#[cfg(unix)]
#[test]
fn the_helper_waits_for_a_child_that_exits() {
    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "sleep 0.3; exit 3".into()],
        cwd: root.path().to_path_buf(),
    };
    let pty =
        SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let started = Instant::now();
    assert_eq!(pty.finish(Duration::from_secs(10)), Some(PaneExitStatus::Code(3)));
    assert!(started.elapsed() >= Duration::from_millis(250), "finish waited for the exit");
    let dropped =
        SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let probe = dropped.child_exit_probe();
    drop(dropped);
    assert_eq!(probe.exit_status(), Some(PaneExitStatus::Code(3)), "the drop waited for the exit");
}

/// A child that never exits fails the test after the bound, and the helper ends it.
#[cfg(unix)]
#[test]
fn the_helper_fails_on_a_child_that_never_exits() {
    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "while :; do sleep 1; done".into()],
        cwd: root.path().to_path_buf(),
    };
    let pty =
        SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    let probe = pty.child_exit_probe();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pty.finish(Duration::from_millis(300))
    }));
    assert!(outcome.is_err(), "finish fails on a child still running");
    assert!(wait_for_exit(&probe, None, Duration::from_secs(10)), "the drop ended the child");
    let ended =
        SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default()).expect("runs");
    assert!(!ended.end(Duration::from_millis(300)), "end reports the child was still running");
}

/// A handed-over PTY's wait must be called: waiting reports the exit, and dropping it unwaited
/// fails the test.
#[cfg(unix)]
#[test]
fn a_handed_over_pty_must_be_waited_for() {
    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "exit 0".into()],
        cwd: root.path().to_path_buf(),
    };
    let (pty, wait) = SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default())
        .expect("runs")
        .hand_over();
    assert!(wait.wait(Duration::from_secs(10)), "the child exited");
    drop(pty);
    let (pty, wait) = SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default())
        .expect("runs")
        .hand_over();
    let unwaited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(wait)));
    assert!(unwaited.is_err(), "an unwaited hand-over fails");
    drop(pty);
}
