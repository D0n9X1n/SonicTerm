// The runtime tests below are Unix-only; the pin and its reader run everywhere.
#[cfg(unix)]
use super::*;
use crate::source_scan::{code_only, without_comments};

/// A file allowed to name both the test's own executable and `PtyHandle`, scoped to named
/// functions: in it, only `ends_its_child` and `spawns_others` may reach `PtyHandle`, and only
/// `ends_its_child` may also name the executable.
struct Listed {
    file: &'static str,
    /// Functions that spawn the test's own executable under a PTY and end it on purpose.
    ends_its_child: &'static [&'static str],
    /// Functions that reach `PtyHandle` only to spawn another program; they never name the
    /// test's own executable.
    spawns_others: &'static [&'static str],
    reason: &'static str,
}

/// Every file allowed to name both, each with the functions that need it and why.
const NAMES_BOTH: &[Listed] = &[
    Listed {
        file: "crates/sonicterm-app/src/app/test_hooks_close_baseline_detached_fixture.rs",
        ends_its_child: &["run_detached_preservation"],
        spawns_others: &[],
        reason: "the close baseline measures the app's own teardown of a live console child, so \
                 the child must still be running when the app closes the pane; Windows only, \
                 outside coverage",
    },
    Listed {
        file: "crates/sonicterm-app/examples/perf_scenarios/delivery.rs",
        ends_its_child: &["read_replay"],
        spawns_others: &[],
        reason: "the delivery replay stops the role program once its checks complete, as a pane \
                 close would; Windows only, outside coverage",
    },
    Listed {
        file: "crates/sonicterm-io/src/pty_spawn_tests.rs",
        ends_its_child: &[],
        spawns_others: &[
            "spawn_command_with_missing_cwd_fails",
            "spawn_command_failure_starts_nothing",
            "a_file_the_kernel_refuses_never_runs_in_a_shell",
            "a_script_runs_directly_with_its_argv_and_folder",
            "a_direct_launch_keeps_raw_environment_values",
            "a_direct_launch_inherits_no_stray_descriptor",
            "a_direct_launch_that_cannot_close_its_descriptors_is_refused",
            "launch_reporting_descriptor",
            "path_snapshot_fixture",
            "environment_read_once_fixture",
            "a_direct_launch_makes_one_raw_environment_read",
        ],
        reason: "these launch shells, scripts and missing programs through PtyHandle to test the \
                 launch itself; the file runs its own binary only through Command or \
                 SelfSpawnedPty",
    },
    Listed {
        file: "crates/sonicterm-app/src/app/pty_test_support_tests.rs",
        ends_its_child: &[],
        spawns_others: &["timeout_reaps_real_pty_and_reports_last_phase"],
        reason: "the deadline test kills a real shell PTY on purpose; the file runs its own \
                 binary only through Command",
    },
    Listed {
        file: "crates/sonicterm-app/src/app/mod_close_baseline_tests.rs",
        ends_its_child: &[],
        spawns_others: &["prepare_pane_with_ready_output"],
        reason: "the close baseline gives the app a live shell PTY to close; the file runs its \
                 own binary only through Command",
    },
];

/// `path` with every separator spelled '/', as the allowlist and every report spell it.
fn normalized(path: &str) -> String {
    path.replace('\\', "/")
}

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
                found.push((normalized(&format!("crates/{}", relative.to_string_lossy())), text));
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

/// The byte offsets where `word` stands as a whole identifier in `code`.
fn word_at(code: &str, word: &str) -> Vec<usize> {
    let ident = |chr: Option<char>| chr.is_some_and(|chr| chr.is_alphanumeric() || chr == '_');
    code.match_indices(word)
        .map(|(at, _)| at)
        .filter(|&at| {
            !ident(code[..at].chars().next_back()) && !ident(code[at + word.len()..].chars().next())
        })
        .collect()
}

/// Where `code` names the test's own executable: `current_exe` in code, or a `CARGO_BIN_EXE_`
/// name, which only a literal spells, so `kept` (comments blanked, literals kept) is read for it.
fn self_references(code: &str, kept: &str) -> Vec<usize> {
    let mut at = word_at(code, "current_exe");
    at.extend(kept.match_indices("CARGO_BIN_EXE_").map(|(at, _)| at));
    at.sort_unstable();
    at
}

/// Where `code` renames `PtyHandle` with `as`, in a `use` item or anywhere else.
fn pty_aliases(code: &str) -> Vec<usize> {
    let ident = |chr: Option<char>| chr.is_some_and(|chr| chr.is_alphanumeric() || chr == '_');
    word_at(code, "PtyHandle")
        .into_iter()
        .filter(|&at| {
            let rest = code[at + "PtyHandle".len()..].trim_start();
            rest.strip_prefix("as").is_some_and(|after| !ident(after.chars().next()))
        })
        .collect()
}

/// Where `code` can reach `PtyHandle`: the name itself, or a glob import of the `pty` module,
/// `pty::*` or `pty::{.., *}`. An alias is refused by [`pty_aliases`], so no other name reaches it.
fn pty_references(code: &str) -> Vec<usize> {
    let mut at = word_at(code, "PtyHandle");
    for (path, _) in code.match_indices("pty") {
        let rest = code[path + 3..].trim_start();
        let Some(rest) = rest.strip_prefix("::") else {
            // When: `pty` is not followed by a path separator, it imports nothing.
            continue;
        };
        let rest = rest.trim_start();
        let glob = rest.starts_with('*')
            || rest.strip_prefix('{').is_some_and(|group| {
                group.split('}').next().is_some_and(|items| items.contains('*'))
            });
        if glob && word_at(&code[path..path + 3], "pty").len() == 1 {
            // When: `glob` holds for a whole `pty` path segment, everything in `pty` is in scope.
            at.push(path);
        }
    }
    at.sort_unstable();
    at
}

/// The 1-based line of byte `at` in `code`.
fn line_of(code: &str, at: usize) -> usize {
    code[..at].matches('\n').count() + 1
}

/// Whether byte `at` of `code` lies in a `use` item, attributes before it skipped.
fn in_use_item(code: &str, at: usize) -> bool {
    let start = code[..at].rfind([';', '}']).map_or(0, |end| end + 1);
    let mut item = code[start..at].trim_start();
    while item.starts_with('#') {
        let Some(close) = item.find(']') else {
            // When: the attribute has no `close`, this is not an item head.
            return false;
        };
        item = item[close + 1..].trim_start();
    }
    let item = item.strip_prefix("pub").map_or(item, |rest| {
        let rest = rest.trim_start();
        rest.strip_prefix('(')
            .and_then(|scope| scope.split_once(')'))
            .map_or(rest, |(_, after)| after)
    });
    item.trim_start().starts_with("use ")
}

/// What the pin finds in one file. Any `as` alias of `PtyHandle` fails, wherever it is. A file
/// that names the test's own executable and can reach `PtyHandle` fails unless `NAMES_BOTH` lists
/// it. In a listed file, `PtyHandle` may be reached only in a `use` item or a listed function, and
/// the executable may be named in any function but those listed in `spawns_others`.
fn unwaited_self_spawns(path: &str, text: &str) -> Vec<String> {
    let path = normalized(path);
    if path.ends_with("crates/sonicterm-io/src/self_spawn.rs") {
        // When: `path` is the helper itself, the one place that spawns and waits.
        return Vec::new();
    }
    let code = code_only(text);
    let aliases: Vec<String> = pty_aliases(&code)
        .into_iter()
        .map(|at| format!("{path}:{} renames PtyHandle; name it PtyHandle", line_of(&code, at)))
        .collect();
    if !aliases.is_empty() {
        // When: an alias renames `PtyHandle`, which no file needs, so a reach could hide behind it.
        return aliases;
    }
    let kept = without_comments(text);
    let selves = self_references(&code, &kept);
    let ptys = pty_references(&code);
    let (Some(&first_self), Some(&first_pty)) = (selves.first(), ptys.first()) else {
        // When: the file lacks either name, it cannot hand its own executable to `PtyHandle`.
        return Vec::new();
    };
    let Some(listed) = NAMES_BOTH.iter().find(|listed| path.ends_with(listed.file)) else {
        // When: `NAMES_BOTH` does not list the file, naming both is the failure.
        return vec![format!(
            "{path}:{} names the test's own executable and {path}:{} reaches PtyHandle",
            line_of(&code, first_self),
            line_of(&code, first_pty),
        )];
    };
    let functions = functions(&code);
    let owner = |at: usize| enclosing(&functions, at).map(|(name, ..)| name.as_str());
    let mut found = Vec::new();
    let mut reported = Vec::new();
    for at in ptys {
        let allowed = match owner(at) {
            Some(name) => {
                listed.ends_its_child.contains(&name) || listed.spawns_others.contains(&name)
            }
            None => in_use_item(&code, at),
        };
        if !allowed && !reported.contains(&owner(at)) {
            // When: the reference is neither in a `use` item nor in a listed function.
            reported.push(owner(at));
            let place =
                owner(at).map_or("outside any function".to_owned(), |name| format!("in fn {name}"));
            found
                .push(format!("{path}:{} {place} reaches PtyHandle, unlisted", line_of(&code, at)));
        }
    }
    for at in selves {
        let Some(name) = owner(at).filter(|name| listed.spawns_others.contains(name)) else {
            // When: no function listed in `spawns_others` holds the reference.
            continue;
        };
        if !reported.contains(&Some(name)) {
            // When: this function has not been reported yet.
            reported.push(Some(name));
            found.push(format!(
                "{path}:{} in fn {name} names the test's own executable, listed to spawn others",
                line_of(&code, at)
            ));
        }
    }
    found
}

/// No test hands its own executable, or a sibling test binary, to `PtyHandle`: each goes through
/// [`SelfSpawnedPty`], which waits for the child's own exit before the drop, so a child built for
/// coverage always finishes writing its profile. A file that names both is refused unless
/// `NAMES_BOTH` lists it with its reason. Every listed file must still name both, and every
/// listed function must still be there once and still need its listing.
#[test]
fn every_self_spawn_goes_through_the_helper() {
    let sources = workspace_sources();
    assert!(sources.len() > 1000, "the scan reads the workspace: {} files", sources.len());
    let found: Vec<String> =
        sources.iter().flat_map(|(path, text)| unwaited_self_spawns(path, text)).collect();
    assert_eq!(found, Vec::<String>::new(), "use sonicterm_io::self_spawn::SelfSpawnedPty");
    for Listed { file, ends_its_child, spawns_others, reason } in NAMES_BOTH {
        let (_, text) = sources
            .iter()
            .find(|(path, _)| path.ends_with(file))
            .unwrap_or_else(|| panic!("the listed file {file} exists"));
        let code = code_only(text);
        let kept = without_comments(text);
        let selves = self_references(&code, &kept);
        let ptys = pty_references(&code);
        assert!(
            !selves.is_empty() && !ptys.is_empty(),
            "{file} no longer names both; drop it from NAMES_BOTH ({reason})"
        );
        let functions = functions(&code);
        let inside = |name: &str, refs: &[usize]| {
            refs.iter().any(|&at| enclosing(&functions, at).is_some_and(|owner| owner.0 == name))
        };
        for name in ends_its_child.iter().chain(spawns_others.iter()) {
            let count = functions.iter().filter(|function| function.0 == *name).count();
            assert_eq!(count, 1, "the listed fn {name} is in {file} once ({reason})");
            assert!(inside(name, &ptys), "the listed fn {name} still reaches PtyHandle in {file}");
        }
        for name in *ends_its_child {
            assert!(inside(name, &selves), "the listed fn {name} still names both in {file}");
        }
    }
}

/// The pin's own reading: a file naming its own executable and `PtyHandle` in code fails, by any
/// spelling (an alias, a glob import, a spawn in a helper fn or a closure); prose, a file naming
/// only one of them, a listed file, a listed function and the helper do not.
#[test]
fn the_self_spawn_pin_reads_code_not_prose() {
    let file = "crates/x/src/a.rs";
    let refused = |text: &str| unwaited_self_spawns(file, text);
    let direct = "fn t() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = PtyHandle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(
        refused(direct),
        [format!("{file}:2 names the test's own executable and {file}:3 reaches PtyHandle")]
    );
    let named = "fn u() {\n    let pty = PtyHandle::spawn_with_args(env!(\"CARGO_BIN_EXE_helper\"), &[], 80, 24);\n}\n";
    assert_eq!(refused(named).len(), 1, "a sibling binary");
    let alias = "use sonicterm_io::pty::PtyHandle as P;\nfn t() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = P::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(refused(alias).len(), 1, "an alias");
    let glob = "use sonicterm_io::pty::*;\nfn t() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = Handle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(refused(glob).len(), 1, "a glob import");
    let grouped =
        "use sonicterm_io::pty::{self, *};\nfn t() {\n    let exe = std::env::current_exe();\n}\n";
    assert_eq!(refused(grouped).len(), 1, "a glob inside a group");
    let helper = "fn t() {\n    let exe = std::env::current_exe().unwrap();\n    start(&exe);\n}\nfn start(exe: &Path) {\n    let pty = PtyHandle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(refused(helper).len(), 1, "a spawn moved into a helper fn");
    let closure = "static START: fn(&Path) = |exe| { PtyHandle::spawn_with_args(exe, &[], 80, 24); };\nfn t() {\n    START(&std::env::current_exe().unwrap());\n}\n";
    assert_eq!(refused(closure).len(), 1, "a spawn in a closure");
    let helped = "fn w() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = SelfSpawnedPty::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(refused(helped), Vec::<String>::new());
    let prose = "// current_exe() then PtyHandle::spawn_command\n/// use pty::*;\nfn x() {\n    let s = \"current_exe() PtyHandle::spawn pty::*\";\n    let child = Command::new(std::env::current_exe().unwrap()).spawn();\n}\n";
    assert_eq!(refused(prose), Vec::<String>::new(), "prose and literals name nothing");
    let other =
        "fn z() {\n    let pty = PtyHandle::spawn(\"/bin/sh\", 80, 24);\n}\nfn empty_pty() {}\n";
    assert_eq!(refused(other), Vec::<String>::new(), "PtyHandle alone");
    let listed = &NAMES_BOTH[1];
    let allowed = format!("use sonicterm_io::pty::PtyHandle;\nfn {}() {{\n    let exe = std::env::current_exe();\n    let pty = PtyHandle::spawn_with_args(&exe, &[], 80, 24);\n}}\n", listed.ends_its_child[0]);
    assert_eq!(unwaited_self_spawns(listed.file, &allowed), Vec::<String>::new());
    let unrelated = NAMES_BOTH[2].file;
    assert_eq!(
        unwaited_self_spawns(unrelated, direct),
        [format!("{unrelated}:3 in fn t reaches PtyHandle, unlisted")],
        "a listed file is still read per function"
    );
    let other = NAMES_BOTH[2].spawns_others[0];
    let turned = format!("fn {other}() {{\n    let exe = std::env::current_exe();\n    let pty = PtyHandle::spawn(\"/bin/sh\", 80, 24);\n}}\n");
    assert_eq!(
        unwaited_self_spawns(unrelated, &turned),
        [format!(
            "{unrelated}:2 in fn {other} names the test's own executable, listed to spawn others"
        )],
        "a function listed to spawn others may not name the executable"
    );
    let floating = "static START: fn(&Path) = |exe| { PtyHandle::spawn_with_args(exe, &[], 80, 24); };\nfn t() {\n    START(&std::env::current_exe().unwrap());\n}\n";
    assert_eq!(
        unwaited_self_spawns(unrelated, floating),
        [format!("{unrelated}:1 outside any function reaches PtyHandle, unlisted")],
        "a reach outside every function and `use` item"
    );
    assert_eq!(
        unwaited_self_spawns("crates/sonicterm-io/src/self_spawn.rs", direct),
        Vec::<String>::new()
    );
}

/// An `as` alias of `PtyHandle` fails anywhere but the helper, in a `use` line or not, in a listed
/// file or not, so a function can reach `PtyHandle` only by its name or a glob import.
#[test]
fn an_alias_of_pty_handle_fails_everywhere() {
    let listed = NAMES_BOTH[2].file;
    let aliased = "use x::PtyHandle as P;\nfn f() {\n    let _ = current_exe();\n    P::spawn_with_args(\"sh\", &[], 80, 24);\n}\n";
    assert_eq!(
        unwaited_self_spawns(listed, aliased),
        [format!("{listed}:1 renames PtyHandle; name it PtyHandle")],
        "an alias in a listed file"
    );
    let file = "crates/x/src/a.rs";
    let inner =
        "fn g() {\n    use x::{PtyHandle\n        as Q};\n    Q::spawn(\"/bin/sh\", 80, 24);\n}\n";
    assert_eq!(
        unwaited_self_spawns(file, inner),
        [format!("{file}:2 renames PtyHandle; name it PtyHandle")],
        "an alias inside a function, without the executable"
    );
    let two = "use x::PtyHandle as P;\nuse y::PtyHandle as R;\n";
    assert_eq!(unwaited_self_spawns(file, two).len(), 2, "each alias is reported");
    let prose = "// use x::PtyHandle as P;\nfn h() {\n    let s = \"PtyHandle as P\";\n    let handle = PtyHandle::spawn(\"/bin/sh\", 80, 24);\n    let cast = handles as usize;\n}\n";
    assert_eq!(unwaited_self_spawns(file, prose), Vec::<String>::new(), "prose and other casts");
    assert_eq!(
        unwaited_self_spawns("crates/sonicterm-io/src/self_spawn.rs", aliased),
        Vec::<String>::new()
    );
}

/// The pin reads paths in Windows spelling as it reads '/' ones, and reports them with '/'.
#[test]
fn the_self_spawn_pin_normalizes_windows_paths() {
    assert_eq!(normalized("crates\\sonicterm-io\\src\\a.rs"), "crates/sonicterm-io/src/a.rs");
    let windows = |path: &str| path.replace('/', "\\");
    let listed = &NAMES_BOTH[1];
    let allowed = format!("fn {}() {{\n    let exe = std::env::current_exe();\n    let pty = PtyHandle::spawn_with_args(&exe, &[], 80, 24);\n}}\n", listed.ends_its_child[0]);
    assert_eq!(unwaited_self_spawns(&windows(listed.file), &allowed), Vec::<String>::new());
    let direct = "fn t() {\n    let exe = std::env::current_exe().unwrap();\n    let pty = PtyHandle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}\n";
    assert_eq!(
        unwaited_self_spawns("crates\\x\\src\\a.rs", direct),
        ["crates/x/src/a.rs:2 names the test's own executable and crates/x/src/a.rs:3 reaches PtyHandle"]
    );
    assert_eq!(
        unwaited_self_spawns(&windows("crates/sonicterm-io/src/self_spawn.rs"), direct),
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

/// A wait that starts after the owner dropped the PTY of a still-running child does not report a
/// clean exit: the exit it would see is the one the owner's teardown caused.
#[cfg(unix)]
#[test]
fn a_wait_after_the_owner_dropped_a_live_child_is_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let spawn = CommandSpawn {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "while :; do sleep 1; done".into()],
        cwd: root.path().to_path_buf(),
    };
    let (pty, wait) = SelfSpawnedPty::spawn_command(&spawn, 80, 24, &ShellSpawnOpts::default())
        .expect("runs")
        .hand_over();
    drop(pty);
    assert!(
        !wait.wait(Duration::from_secs(10)),
        "an exit the owner's teardown caused is not clean"
    );
}

/// A drain under output that never pauses stops at its deadline, so the wait stays bounded.
#[test]
fn the_drain_stops_at_its_deadline_under_sustained_output() {
    use super::drain_until;
    use std::time::{Duration, Instant};
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drain_until(|| true, Instant::now() + Duration::from_millis(100));
        let _ = done.send(());
    });
    assert!(
        finished.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the drain stopped at its deadline"
    );
}

/// A listed file that gains a new function naming its own executable and reaching `PtyHandle`,
/// directly or through a helper in the same file, is reported: a listing covers only its named
/// functions.
#[test]
fn a_new_self_spawn_in_a_listed_file_is_reported() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for Listed { file, .. } in NAMES_BOTH {
        let text = std::fs::read_to_string(workspace.join(file)).expect("read the listed file");
        assert_eq!(unwaited_self_spawns(file, &text), Vec::<String>::new(), "{file} today");
        let direct = format!("{text}\nfn added_direct() {{\n    let exe = std::env::current_exe().unwrap();\n    let pty = PtyHandle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}}\n");
        assert_eq!(unwaited_self_spawns(file, &direct).len(), 1, "{file}: a direct spawn");
        let through = format!("{text}\nfn added_through_helper() {{\n    start(&std::env::current_exe().unwrap());\n}}\nfn start(exe: &Path) {{\n    let pty = PtyHandle::spawn_with_args(exe.to_str().unwrap(), &[], 80, 24);\n}}\n");
        assert_eq!(unwaited_self_spawns(file, &through).len(), 1, "{file}: a spawn in a helper fn");
    }
}
