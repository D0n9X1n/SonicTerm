//! Pins argument parsing and the refusals that happen before any window opens.

use std::ffi::OsStr;
use std::path::PathBuf;

use super::*;
use crate::scenarios::Host;

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn run_parses_every_flag_in_any_order_after_the_id() {
    // The comparison script passes these flags; the scratch directory may come before them.
    let full = parse_run(&args(&[
        "S2",
        "--variant",
        "flood",
        "--managed",
        "--short",
        "--laps",
        "--harness-hash",
        "0a1B2c",
        "/tmp/perf-s2",
    ]));
    let expected = RunArgs {
        scenario: "S2",
        variant: "flood",
        managed: true,
        short: true,
        laps: true,
        counters: false,
        harness_hash: Some("0a1B2c".into()),
        scratch: "/tmp/perf-s2".into(),
        matrix: None,
        capture_delivery: false,
    };
    assert_eq!(full, Ok(expected));
    let plain = RunArgs {
        scenario: "S1",
        variant: "default",
        managed: false,
        short: false,
        laps: false,
        counters: false,
        harness_hash: None,
        scratch: "/tmp/perf-s1".into(),
        matrix: None,
        capture_delivery: false,
    };
    assert_eq!(parse_run(&args(&["S1", "/tmp/perf-s1"])), Ok(plain));
    let trailing = parse_run(&args(&["S1", "/tmp/perf-s1", "--short"]));
    assert!(matches!(trailing, Ok(RunArgs { short: true, .. })));
}

/// The checkpoint launches one controlled shell for each new owner. The retained window reuses
/// its original shell; its second input cannot be counted as a fresh process launch.
#[test]
fn startup_checkpoint_keeps_private_shells_and_the_spawn_control() {
    use crate::scenarios::{Driver, Step, Workload};
    let plan = scenarios::plan_for("S1", "startup", true, Host::Posix).unwrap();
    assert_eq!(plan.roles, vec![Workload::IdleShell; 4]);
    assert!(matches!(plan.steps.as_slice(), [Step::Checkpoint("end")]));
    assert!(scenarios::plan_for("S1", "startup", true, Host::Windows).is_none());
    assert!(scenarios::plan_for("S1", "startup", false, Host::Posix).is_none());
    assert!(!scenarios::find("S1").unwrap().variants.contains(&"startup"));
    let nonce = "0123456789abcdef";
    let script = crate::workload::role_script(&plan, "/tmp/startup", nonce);
    // The real shell emits its own prompt, without waiting for the driver's polling interval.
    let session = script.find("mv \"$scratch/sessions/").unwrap();
    let prompt = script.find("export PS1=").unwrap();
    assert!(session < prompt && script[prompt..].contains(nonce));
    assert!(script[prompt..].contains("exec /bin/zsh -f"));
    assert!(!script[..prompt].contains("$scratch/acks/"));
    assert!(!script[..prompt].contains("$scratch/go/"));
    for (variant, cadence) in [("default", 0), ("spawn", 10)] {
        let control = scenarios::plan_for("S2", variant, true, Host::Posix).unwrap();
        let Step::Phase(phase) = &control.steps[0] else { panic!("missing typing control") };
        assert!(matches!(phase.driver, Driver::Typing {
            chars: 200, per_second: 10, spawn_every, ..
        } if spawn_every == cadence));
    }
}

/// Each libtest child has its own runner identity; no other test sees hosted admission flags.
#[test]
fn startup_parser_requires_a_hosted_managed_checkpoint() {
    const CHILD: &str = "SONICTERM_TEST_STARTUP_PARSER";
    let Ok(mode) = std::env::var(CHILD) else {
        let name = concat!(module_path!(), "::startup_parser_requires_a_hosted_managed_checkpoint");
        let test = name.split_once("::").unwrap().1;
        for (mode, actions, runner) in [
            ("hosted", "true", "github-hosted"),
            ("private", "true", "self-hosted"),
            ("local", "false", "github-hosted"),
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact"])
                .env(CHILD, mode)
                .env("GITHUB_ACTIONS", actions)
                .env("RUNNER_ENVIRONMENT", runner)
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && report.contains("1 passed"), "{mode}: {report}");
        }
        return;
    };
    let hash = "a9".repeat(32);
    let valid = args(&[
        "S1",
        "--variant",
        "startup",
        "--short",
        "--managed",
        "--harness-hash",
        &hash,
        "scratch",
    ]);
    let parse = |command: &[String]| parse_run_on(command, Host::Posix);
    assert_eq!(parse_run_on(&valid, Host::Windows).unwrap_err(), "S1 has no variant startup");
    if mode != "hosted" || !cfg!(target_os = "macos") {
        assert_eq!(parse(&valid).unwrap_err(), "S1 has no variant startup");
        return;
    }
    let request = parse(&valid).unwrap();
    assert_eq!((request.scenario, request.variant), ("S1", "startup"));
    assert!(request.short && request.managed && !request.capture_delivery);
    assert_eq!(request.harness_hash.as_ref(), Some(&hash));
    let refusal = "startup requires a short managed run with a full harness hash";
    let mut other = valid.clone();
    other[0] = "S2".into();
    assert_eq!(parse(&other).unwrap_err(), "S2 has no variant startup");
    for flag in ["--short", "--managed", "--harness-hash"] {
        let mut command = valid.clone();
        command.retain(|arg| arg != flag && !(flag == "--harness-hash" && arg == &hash));
        assert_eq!(parse(&command).unwrap_err(), refusal, "{flag}");
    }
    for bad in [hash[..63].to_owned(), format!("{hash}0"), hash.to_uppercase()] {
        let mut command = valid.clone();
        command[6] = bad;
        assert_eq!(parse(&command).unwrap_err(), refusal);
    }
    let mut nonhex = valid.clone();
    nonhex[6] = "g".repeat(64);
    assert!(parse(&nonhex).unwrap_err().ends_with("is not hex"));
    let mut capture = valid.clone();
    capture.insert(capture.len() - 1, "--capture-delivery".into());
    assert_eq!(parse(&capture).unwrap_err(), refusal);
    let mut laps = valid.clone();
    laps.push("--laps".into());
    assert!(parse(&laps).unwrap().laps);
    laps.push("--counters".into());
    if cfg!(feature = "perf-counters") {
        assert_eq!(parse(&laps).unwrap_err(), refusal);
        let mut counters = valid;
        counters.push("--counters".into());
        assert!(parse(&counters).unwrap().counters);
    } else {
        assert!(parse(&laps).unwrap_err().contains("lacks the perf-counters feature"));
    }
}

/// The dedicated command is hosted, full, timed and managed only; it never extends the catalog.
#[test]
fn pane_matrix_admits_only_the_exact_hosted_command() {
    let hash = "af".repeat(32);
    let command = args(&["4:multiple", "--managed", "--harness-hash", &hash, "/tmp/matrix"]);
    let request = parse_matrix(&command, false, true).unwrap();
    assert!(request.managed && !request.short && !request.laps && !request.counters);
    assert_eq!(request.matrix.unwrap().name(), "4:multiple");
    assert!(!scenarios::list_json().contains("matrix"));
    assert!(parse_run(&command).is_err());
    assert!(parse_matrix(&command, true, true).is_err());
    assert!(parse_matrix(&command, false, false).is_err());
    for flag in ["--short", "--laps", "--alloc", "--counters", "--capture-delivery", "--variant"] {
        let mut bad = command.clone();
        bad.push(flag.into());
        assert!(parse_matrix(&bad, false, true).is_err());
    }
    for index in 0..command.len() {
        let mut bad = command.clone();
        bad.remove(index);
        assert!(parse_matrix(&bad, false, true).is_err());
    }
    for invalid in ["ab", &"FF".repeat(32), &"gg".repeat(32)] {
        let mut bad = command.clone();
        bad[3] = invalid.into();
        assert!(parse_matrix(&bad, false, true).is_err());
    }
}

/// The foreground is role one in splits. The matrix reuses the full wide setups and control plans.
#[test]
fn pane_matrix_selects_only_physical_loads_and_full_control_workloads() {
    use crate::scenarios::{Driver, Step, Workload};
    let parse = |name: &str| {
        parse_matrix(
            &args(&[name, "--managed", "--harness-hash", &"af".repeat(32), "/tmp/run"]),
            false,
            true,
        )
    };
    for bad in [
        "",
        "1:one",
        "2:multiple",
        "1:multiple",
        "3:all",
        "02:one",
        "64:quiet",
        "2:control-S2",
        "1:unknown",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    for count in [1, 2, 4, 8, 16, 32] {
        for (load, writers) in [("quiet", 0), ("one", 1), ("multiple", 2), ("all", count)] {
            let name = format!("{count}:{load}");
            if writers >= count && load != "all" {
                assert!(parse(&name).is_err());
                continue;
            }
            let cell = parse(&name).unwrap().matrix.unwrap();
            let plan = cell.plan();
            assert_eq!(cell.name(), name);
            assert_eq!(plan.roles.len(), count);
            assert_eq!(
                plan.roles.iter().filter(|role| **role == Workload::SustainedFlood).count(),
                writers
            );
            assert_eq!(plan.roles[cell.foreground()] == Workload::SustainedFlood, load == "all");
            assert!(matches!(&plan.steps[0], Step::Phase(phase) if matches!(phase.driver,
                Driver::Typing { role, chars: 600, .. } if role == usize::from(count > 1))));
        }
    }
    for scenario in ["S2", "S3"] {
        let cell = parse(&format!("1:control-{scenario}")).unwrap().matrix.unwrap();
        let plan = cell.plan();
        let control = scenarios::plan(scenario, "default", false).unwrap();
        assert_eq!(plan.scenario, scenario);
        assert_eq!(plan.roles, control.roles);
        assert_eq!(plan.steps, control.steps);
    }
}

#[test]
fn malformed_run_arguments_are_refused() {
    // Each refusal exits 2 before any window opens, so a typo never measures the wrong thing.
    let cases: &[&[&str]] = &[
        &[],
        &["S14", "/tmp/perf"],
        &["S1", "--variant", "flood", "/tmp/perf"],
        &["S1", "--variant"],
        &["S1"],
        &["S1", "/tmp/one", "/tmp/two"],
        &["S1", "--short", "--short", "/tmp/perf"],
        &["S2", "--variant", "flood", "--variant", "default", "/tmp/perf"],
        &["S1", "--harness-hash", "xyz", "/tmp/perf"],
        &["S1", "--harness-hash", "", "/tmp/perf"],
        &["S1", "--harness-hash"],
        &["S1", "--bogus", "/tmp/perf"],
    ];
    for bad in cases {
        assert!(parse_run(&args(bad)).is_err(), "{bad:?} parsed");
    }
}

#[test]
fn list_alone_succeeds_and_anything_else_prints_usage() {
    // `--list` works on every platform; anything else that is not `--run` is a refusal.
    assert_eq!(run_code(&args(&["--list"]), None), 0);
    assert_eq!(run_code(&args(&["--list", "extra"]), None), 2);
    assert_eq!(run_code(&args(&[]), None), 2);
    assert_eq!(run_code(&args(&["--bogus"]), None), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn malformed_run_is_refused_before_anything_is_created() {
    // Parsing and the scratch check fail first, so no directory or window is created.
    assert_eq!(run_code(&args(&["--run", "S13", "/tmp/perf-never"]), None), 2);
    assert_eq!(run_code(&args(&["--run", "S1", "relative-scratch"]), None), 2);
    assert!(!std::path::Path::new("relative-scratch").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_refuses_before_scratch_for_unsupported_requests_and_missing_host() {
    // Use a valid fresh path. Unit-test admission has no hosted credentials or display, even on CI.
    let root = tempfile::tempdir().unwrap();
    let scratch = root.path().join("never-created");
    let name = scratch.to_str().unwrap();
    let hash = "af".repeat(32);
    let supported = args(&["--run", "S2", "--managed", "--short", "--harness-hash", &hash, name]);
    let mut unsupported = supported.clone();
    unsupported[1] = "S1".into();
    for command in [unsupported, supported] {
        let request = parse_run(&command[1..]).unwrap();
        check_scratch(name, &std::env::temp_dir().canonicalize().unwrap()).unwrap();
        assert_eq!(run_code(&command, None), 2);
        assert!(!scratch.try_exists().unwrap());
        // Exercise native preflight even if inherited logging controls caused an earlier CLI refusal.
        assert_eq!(crate::probe::run(&request, None), 2);
        assert!(!scratch.try_exists().unwrap());
    }
}

#[test]
fn scratch_must_be_a_new_absolute_directory_under_the_temp_root() {
    // A reused or outside directory could mix runs or write where the harness must not.
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("perf-scenarios-cli-{pid}"));
    let outside = std::env::temp_dir().join(format!("perf-scenarios-cli-outside-{pid}"));
    for dir in [&root, &outside] {
        let _ = std::fs::remove_dir_all(dir);
    }
    std::fs::create_dir_all(root.join("existing")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let canonical_root = root.canonicalize().unwrap();
    let fresh = format!("{}/new-run", root.display());
    assert_eq!(check_scratch(&fresh, &canonical_root), Ok(PathBuf::from(&fresh)));
    for refused in [
        "relative/run".to_owned(),
        "/".to_owned(),
        format!("{}/existing", root.display()),
        format!("{}/missing-parent/run", root.display()),
        format!("{}/run", outside.display()),
        format!("{}/it's", root.display()),
        format!("{}/tab\there", root.display()),
    ] {
        assert!(check_scratch(&refused, &canonical_root).is_err(), "{refused} accepted");
    }
    for dir in [&root, &outside] {
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn inherited_no_color_or_rust_log_is_refused() {
    // NO_COLOR changes rendering and RUST_LOG replaces the configured log level.
    assert!(check_environment(None, None).is_ok());
    assert!(check_environment(Some(OsStr::new("1")), None).is_err());
    assert!(check_environment(Some(OsStr::new("")), None).is_err(), "set but empty still counts");
    assert!(check_environment(None, Some(OsStr::new("debug"))).is_err());
    assert!(check_environment(None, Some(OsStr::new(""))).is_err());
}

#[test]
fn counters_are_accepted_only_by_a_build_with_the_counter_api() {
    // A build without perf-counters refuses --counters with exit 2 before any window opens;
    // a build with it accepts the flag once.
    let parsed = parse_run(&args(&["S1", "--counters", "/tmp/perf-s1"]));
    if cfg!(feature = "perf-counters") {
        assert!(matches!(parsed, Ok(RunArgs { counters: true, .. })), "{parsed:?}");
    } else {
        let reason = parsed.unwrap_err();
        assert!(reason.contains("lacks the perf-counters feature"), "{reason}");
    }
    if cfg!(all(target_os = "macos", not(feature = "perf-counters"))) {
        // The refusal comes from parsing, so no scratch directory or window is created.
        let code = run_code(&args(&["--run", "S1", "--counters", "/tmp/perf-never-created"]), None);
        assert_eq!(code, REFUSED);
    }
    let twice = parse_run(&args(&["S1", "--counters", "--counters", "/tmp/perf-s1"]));
    assert_eq!(twice, Err("--counters given twice".to_owned()));
}

#[test]
fn program_mode_needs_no_arguments_and_a_scratch_variable() {
    // ConPTY starts a pane's shell with no arguments; any argument means the harness's own CLI.
    let scratch = || Some(std::ffi::OsString::from(r"C:\Temp\perf-run"));
    assert_eq!(program_scratch(&[], scratch()), Some(PathBuf::from(r"C:\Temp\perf-run")));
    assert_eq!(program_scratch(&args(&["--list"]), scratch()), None);
    assert_eq!(program_scratch(&args(&[""]), scratch()), None);
    assert_eq!(program_scratch(&[], None), None);
    assert_eq!(program_scratch(&[], Some(std::ffi::OsString::new())), None);
}

#[test]
fn harness_path_that_would_break_the_toml_is_refused() {
    // The harness path becomes a TOML literal string, which a quote or control character ends early.
    assert_eq!(check_harness_shell(r"C:\Temp\target\debug\examples\perf_scenarios.exe"), Ok(()));
    assert!(check_harness_shell(r"C:\Users\it's\perf_scenarios.exe").is_err());
    assert!(check_harness_shell("C:\\Temp\\tab\there.exe").is_err());
}

#[test]
fn presenter_variants_are_refused_off_windows() {
    // On macOS `force` only degrades pacing and no key message can be posted, so these run only on Windows.
    for variant in ["gdi", "wgpu", "role-exit", "keys"] {
        assert!(variant_supported(variant, Host::Windows), "{variant}");
        assert!(!variant_supported(variant, Host::Posix), "{variant}");
    }
    for variant in ["default", "flood", "sync", "selection-drag"] {
        assert!(
            variant_supported(variant, Host::Posix) && variant_supported(variant, Host::Windows)
        );
    }
    // parse_run applies the build host's answer, so the refusal comes before any window opens.
    let parsed = parse_run(&args(&["S1", "--variant", "gdi", "/tmp/perf-s1"]));
    assert_eq!(parsed.is_ok(), cfg!(windows), "{parsed:?}");
}

#[test]
fn capture_delivery_is_refused_off_windows() {
    // The replay runs the harness under ConPTY, so it exists only on Windows. It takes none of a
    // measured run's flags and replays only the scenarios whose delivery the comparison checks.
    let capture = ["S10", "--variant", "sync", "--short", "--capture-delivery", "C:/tmp/replay"];
    assert!(parse_run_on(&args(&capture), Host::Posix).is_err());
    let parsed = parse_run_on(&args(&capture), Host::Windows).unwrap();
    assert!(parsed.capture_delivery && parsed.short && !parsed.managed);
    assert_eq!((parsed.scenario, parsed.variant), ("S10", "sync"));
    assert_eq!(parsed.scratch, "C:/tmp/replay");
    // Every variant the catalog lists for a replayed scenario is accepted, S11's presenters included.
    for scenario in DELIVERY_SCENARIOS {
        for variant in scenarios::find(scenario).unwrap().variants {
            let request = ["--variant", variant, "--capture-delivery", "C:/tmp/replay"];
            let mut full = vec![scenario];
            full.extend(request);
            assert!(parse_run_on(&args(&full), Host::Windows).is_ok(), "{scenario}/{variant}");
        }
    }
    let refused: &[&[&str]] = &[
        &["S1", "--capture-delivery", "C:/tmp/replay"],
        &["S12", "--capture-delivery", "C:/tmp/replay"],
        &["S10", "--managed", "--capture-delivery", "C:/tmp/replay"],
        &["S10", "--laps", "--capture-delivery", "C:/tmp/replay"],
        &["S10", "--harness-hash", "ab", "--capture-delivery", "C:/tmp/replay"],
        // A replay measures nothing, so it takes no counters either.
        &["S10", "--counters", "--capture-delivery", "C:/tmp/replay"],
        &["S10", "--capture-delivery", "C:/tmp/replay", "C:/tmp/other"],
        &["S10", "--capture-delivery", "C:/tmp/one", "--capture-delivery", "C:/tmp/two"],
        &["S10", "--capture-delivery"],
    ];
    for bad in refused {
        assert!(parse_run_on(&args(bad), Host::Windows).is_err(), "{bad:?} parsed");
    }
    // A measured run is never a capture.
    let measured = parse_run_on(&args(&["S10", "C:/tmp/run"]), Host::Windows).unwrap();
    assert!(!measured.capture_delivery);
}
